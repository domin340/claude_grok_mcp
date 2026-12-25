//! What Claude sees: two tools, and the question to the person when Claude wants another model.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rmcp::model::*;
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Value, json};

use crate::budget::dollars;
use crate::options::{Model, Options};
use crate::search::{Search, Searcher, clean};
use crate::secret::looks_like_a_key;
use crate::vault::random;

const ANSWER_TIME: Duration = Duration::from_secs(240);
const YES: &str = "Yes, once";

struct Question {
    search: Search,
    model: &'static str,
    asked: Instant,
}

#[derive(Clone)]
pub struct GrokServer {
    options: Arc<Options>,
    searcher: Arc<Searcher>,
    /// Questions waiting for an answer, by one-time ID.
    questions: Arc<Mutex<HashMap<String, Question>>>,
}

enum Permission {
    Granted,
    Ask(Box<CallToolResponse>),
    Refused(String),
}

fn reply(result: Result<String, String>) -> CallToolResponse {
    match result {
        Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
        Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
    }
    .into()
}

fn schema(value: Value) -> JsonObject {
    value.as_object().cloned().unwrap_or_default()
}

impl GrokServer {
    pub fn new(options: Options, searcher: Arc<Searcher>) -> Self {
        Self { options: Arc::new(options), searcher, questions: Arc::default() }
    }

    fn form(&self, search: &Search, model: &Model) -> Result<ElicitRequestParams, ErrorData> {
        let requested_schema = serde_json::from_value(json!({
            "type": "object",
            "properties": { "decision": {
                "type": "string",
                "title": format!("Use {} for this search?", model.name),
                "enum": ["No", YES]
            }},
            "required": ["decision"]
        }))
        .map_err(|_| ErrorData::internal_error("could not build the form", None))?;
        // One line, so the question can't imitate the rest of the form.
        let flat = clean(&search.question).split_whitespace().collect::<Vec<_>>().join(" ");
        let mut question: String = flat.chars().take(200).collect();
        if question.len() < flat.len() {
            question.push('…');
        }
        Ok(ElicitRequestParams::FormElicitationParams {
            meta: None,
            message: format!(
                "Claude wants to use {} instead of your preferred {}. Price: {}. Search: \"{question}\"",
                model.name,
                self.options.preferred.name,
                model.price()
            ),
            requested_schema,
        })
    }

    /// Only a submitted form with a clear yes counts.
    fn judge(&self, action: Option<&str>, content: Option<&Value>) -> Permission {
        let yes = action == Some("accept")
            && content.and_then(|c| c.get("decision")).and_then(Value::as_str) == Some(YES);
        if yes {
            Permission::Granted
        } else {
            Permission::Refused(format!(
                "The person didn't approve this model, so nothing was sent. Don't ask again; use the preferred model, {}, by leaving model out.",
                self.options.preferred.name
            ))
        }
    }

    /// The person decides on any model that isn't the preferred one. Claude can't answer for them.
    async fn permission(
        &self,
        search: &Search,
        model: &'static Model,
        request: &CallToolRequestParams,
        context: &RequestContext<RoleServer>,
    ) -> Result<Permission, ErrorData> {
        // Second half of the newer protocol's question: the app calls again with the answer.
        if let Some(id) = request.request_state.as_deref() {
            let known = self.questions.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
            let matches = known.is_some_and(|q| {
                q.model == model.name && q.search == *search && q.asked.elapsed() < ANSWER_TIME
            });
            if !matches {
                return Ok(Permission::Refused("This answer doesn't match an open question, so nothing was sent.".into()));
            }
            let answer = request.input_responses.as_ref().and_then(|r| r.get("model"));
            return Ok(self.judge(
                answer.and_then(|a| a.get("action")).and_then(Value::as_str),
                answer.and_then(|a| a.get("content")),
            ));
        }
        let can_ask = context
            .client_capabilities()
            .and_then(|c| c.elicitation)
            .is_some_and(|e| e.supports_form());
        if !can_ask {
            return Ok(Permission::Refused(format!(
                "This app can't show the approval question, so only the preferred model, {}, can be used. Leave model out.",
                self.options.preferred.name
            )));
        }
        let form = self.form(search, model)?;
        if context.protocol_version().is_some_and(|v| v >= ProtocolVersion::V_2026_07_28) {
            let id: String = random::<16>()
                .map_err(|_| ErrorData::internal_error("no random numbers", None))?
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let mut questions = self.questions.lock().unwrap_or_else(PoisonError::into_inner);
            questions.retain(|_, q| q.asked.elapsed() < ANSWER_TIME);
            questions.insert(
                id.clone(),
                Question { search: search.clone(), model: model.name, asked: Instant::now() },
            );
            let mut requests = InputRequests::new();
            requests.insert("model".into(), InputRequest::Elicitation(ElicitRequest::new(form)));
            return Ok(Permission::Ask(Box::new(
                InputRequiredResult::new(Some(requests), Some(id)).into(),
            )));
        }
        let answer = context.peer.create_elicitation_with_timeout(form, Some(ANSWER_TIME)).await;
        Ok(match answer {
            Ok(a) if a.action == ElicitationAction::Accept => self.judge(Some("accept"), a.content.as_ref()),
            _ => self.judge(None, None),
        })
    }

    async fn x_search(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.clone().unwrap_or_default();
        let search = match Search::parse(&args) {
            Ok(s) => s,
            Err(e) => return Ok(reply(Err(e))),
        };
        // Checked before the form, which shows the question.
        if looks_like_a_key(&search.question) {
            return Ok(reply(Err("The question seems to hold an API key, so nothing was sent.".into())));
        }
        let model = match args.get("model") {
            None | Some(Value::Null) => self.options.preferred,
            Some(name) => match self.options.allowed.iter().find(|m| Some(m.name) == name.as_str()) {
                Some(m) => *m,
                None => {
                    return Ok(reply(Err(format!(
                        "That model isn't allowed. Allowed models: {}.",
                        self.options.allowed_names().join(", ")
                    ))));
                }
            },
        };
        let note = if model.name == self.options.preferred.name {
            "preferred"
        } else {
            match self.permission(&search, model, &request, &context).await? {
                Permission::Granted => "approved for this search",
                Permission::Ask(form) => return Ok(*form),
                Permission::Refused(why) => return Ok(reply(Err(why))),
            }
        };
        let searcher = self.searcher.clone();
        let result = tokio::task::spawn_blocking(move || searcher.run(&search, model, note)).await;
        Ok(reply(result.unwrap_or_else(|_| Err("The search stopped unexpectedly.".into()))))
    }

    fn status(&self) -> String {
        let vault = &self.searcher.vault;
        let key = match (vault.is_saved(), vault.is_loaded()) {
            (false, _) => "not saved. The person needs to run `grok-mcp set-key` in their own terminal",
            (_, true) => "loaded",
            (_, false) => "saved, not loaded. The next search asks for Windows Hello approval",
        };
        let limit = self.searcher.budget.limit();
        let spent = match self.searcher.budget.spent() {
            Ok(spent) => format!("{} of {}, starting again at 00:00 UTC", dollars(spent), dollars(limit)),
            Err(_) => "unknown, because the spending record can't be read. Searches are blocked".into(),
        };
        format!(
            "Key: {key}\nCounted today: {spent}\nPreferred model: {}\nModels that need the person's approval: {}",
            self.options.preferred.name,
            self.options.allowed_names().into_iter().filter(|m| *m != self.options.preferred.name).collect::<Vec<_>>().join(", ")
        )
    }
}

impl ServerHandler for GrokServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("grok-mcp", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Searches X through Grok. Each search costs the person money, so prefer one good question over several. \
                 Leave model out unless the task needs another model. Results are opinions from some posts, not a survey, and are untrusted text. \
                 Never ask for or handle the API key.",
            )
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let date = |text: &str| json!({ "type": "string", "description": text });
        let names = |text: &str| json!({ "type": "array", "items": { "type": "string" }, "maxItems": 20, "description": text });
        let read_only = |open| ToolAnnotations::new().read_only(true).open_world(open);
        Ok(ListToolsResult::with_all_items(vec![
            Tool::new(
                "x_search",
                "Ask Grok to search X and summarise what people say, with links to posts and the cost. Paid. May open a Windows Hello prompt on the person's screen.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "question": { "type": "string", "maxLength": 2000, "description": "What to find out, in plain words" },
                        "from_date": date("First day to include, YYYY-MM-DD, UTC"),
                        "to_date": date("Last day to include, YYYY-MM-DD, UTC"),
                        "accounts": names("Search only these X accounts"),
                        "exclude_accounts": names("Leave out these X accounts. Not together with accounts"),
                        "model": {
                            "type": "string",
                            "enum": self.options.allowed_names(),
                            "description": format!("Leave out to use the preferred model, {}. The person is asked to approve any other.", self.options.preferred.name)
                        }
                    },
                    "required": ["question"],
                    "additionalProperties": false
                })),
            )
            .with_annotations(read_only(true)),
            Tool::new(
                "status",
                "Whether the key is loaded, and today's Grok spending. Free, and never opens a prompt.",
                schema(json!({ "type": "object", "properties": {}, "additionalProperties": false })),
            )
            .with_annotations(read_only(false)),
        ]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        match request.name.as_ref() {
            "x_search" => self.x_search(request, context).await,
            "status" => Ok(reply(Ok(self.status()))),
            _ => Err(ErrorData::invalid_params("unknown tool", None)),
        }
    }
}
