//! What Claude sees: the tools, and the question to the person when Claude wants another model.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rmcp::model::*;
use rmcp::service::{RequestContext, ServiceError};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Value, json};

use crate::budget::dollars;
use crate::card::{self, Cards, Reply, Shown};
use crate::options::{Model, Options};
use crate::search::{Search, Searcher, clean};
use crate::secret::looks_like_a_key;
use crate::vault::random;

const ANSWER_TIME: Duration = Duration::from_secs(240);
/// Without a card on the screen by then, the app probably can't show one.
const CARD_OPENING: Duration = Duration::from_secs(20);
/// Claude Desktop ends a call after four minutes, and the search needs time too.
const CARD_TIME: Duration = Duration::from_secs(100);
const UI: &str = "io.modelcontextprotocol/ui";
const YES: &str = "Yes, once";
const OTHER_MODEL: &str = "x_search_other_model";
const CONTINUE: &str = "x_search_continue";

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
    cards: Arc<Cards>,
    /// Searches waiting for a click on their card, by request.
    later: Arc<Mutex<HashMap<String, Question>>>,
    /// How long a card may take to appear, and to be answered.
    pub card_times: (Duration, Duration),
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

fn shows_forms(context: &RequestContext<RoleServer>) -> bool {
    context.client_capabilities().and_then(|c| c.elicitation).is_some_and(|e| e.supports_form())
}

/// Cards are for apps that can show them and have no form.
fn shows_cards(context: &RequestContext<RoleServer>) -> bool {
    let cards = context
        .client_capabilities()
        .and_then(|c| c.extensions)
        .is_some_and(|e| e.contains_key(UI));
    cards && !shows_forms(context)
}

fn app_name(context: &RequestContext<RoleServer>) -> String {
    context.client_info().map(|c| c.name).unwrap_or_default()
}

fn meta(value: Value) -> MetaObject {
    MetaObject(schema(value))
}

fn schema(value: Value) -> JsonObject {
    value.as_object().cloned().unwrap_or_default()
}

impl GrokServer {
    pub fn new(options: Options, searcher: Arc<Searcher>, cards: Cards) -> Self {
        Self {
            options: Arc::new(options),
            searcher,
            questions: Arc::default(),
            cards: Arc::new(cards),
            later: Arc::default(),
            card_times: (CARD_OPENING, CARD_TIME),
        }
    }

    /// The search as the person sees it: one line, so it can't imitate the rest of the question.
    fn short(search: &Search) -> String {
        let flat = clean(&search.question).split_whitespace().collect::<Vec<_>>().join(" ");
        let mut question: String = flat.chars().take(200).collect();
        if question.len() < flat.len() {
            question.push('…');
        }
        question
    }

    /// What the person reads before allowing another model.
    fn wording(&self, search: &Search, model: &Model) -> String {
        format!(
            "Claude wants to use {} instead of your preferred {}. Price: {}. Search: \"{}\"",
            model.name,
            self.options.preferred.name,
            model.price(),
            Self::short(search)
        )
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
        Ok(ElicitRequestParams::FormElicitationParams {
            meta: None,
            message: self.wording(search, model),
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
            self.refused("The person didn't approve this model, so nothing was sent. Don't request it again unless they ask you to.")
        }
    }

    fn refused(&self, why: &str) -> Permission {
        Permission::Refused(format!("{why} Leaving model out uses the preferred model, {}.", self.options.preferred.name))
    }

    fn cant_ask(&self) -> Permission {
        self.refused("This app can't show the approval question in the chat, so only the preferred model can be used here. Nothing was sent.")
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
        if !shows_forms(context) {
            return Ok(self.cant_ask());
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
            Ok(_) | Err(ServiceError::Timeout { .. }) => self.judge(None, None),
            // The app said it could show the form, but refused to.
            Err(ServiceError::McpError(_)) => self.cant_ask(),
            Err(_) => self.judge(None, None),
        })
    }

    async fn x_search(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let (search, model) = match self.read_request(&request) {
            Ok(r) => r,
            Err(e) => return Ok(reply(Err(e))),
        };
        let note = if model.name == self.options.preferred.name {
            "preferred"
        } else if shows_cards(&context) {
            return Ok(reply(Err(format!("Nothing was sent. Use {OTHER_MODEL} for {}, so the person can allow it in the chat.", model.name))));
        } else {
            match self.permission(&search, model, &request, &context).await? {
                // Nobody would see the answer, so don't pay for it.
                Permission::Granted if context.ct.is_cancelled() => {
                    return Ok(reply(Err("The app stopped waiting, so nothing was sent.".into())));
                }
                Permission::Granted => "approved for this search",
                Permission::Ask(form) => return Ok(*form),
                Permission::Refused(why) => return Ok(reply(Err(why))),
            }
        };
        self.run(search, model, note).await
    }

    fn read_request(&self, request: &CallToolRequestParams) -> Result<(Search, &'static Model), String> {
        let args = request.arguments.clone().unwrap_or_default();
        let search = Search::parse(&args)?;
        // Checked before any question to the person, which shows the search.
        if looks_like_a_key(&search.question) {
            return Err("The question seems to hold an API key, so nothing was sent.".into());
        }
        let model = match args.get("model") {
            None | Some(Value::Null) => self.options.preferred,
            Some(name) => self.options.allowed.iter().find(|m| Some(m.name) == name.as_str()).copied().ok_or_else(|| {
                format!("That model isn't allowed. Allowed models: {}.", self.options.allowed_names().join(", "))
            })?,
        };
        Ok((search, model))
    }

    async fn run(&self, search: Search, model: &'static Model, note: &'static str) -> Result<CallToolResponse, ErrorData> {
        let searcher = self.searcher.clone();
        let result = tokio::task::spawn_blocking(move || searcher.run(&search, model, note)).await;
        Ok(reply(result.unwrap_or_else(|_| Err("The search stopped unexpectedly.".into()))))
    }

    /// Puts the question on a card. Claude Desktop draws the card only once this call has ended,
    /// so it returns at once and Claude waits for the click with a second call in the same reply.
    async fn other_model(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let (search, model) = match self.read_request(&request) {
            Ok(r) => r,
            Err(e) => return Ok(reply(Err(e))),
        };
        if model.name == self.options.preferred.name {
            return self.run(search, model, "preferred").await;
        }
        let shown = Shown {
            model: model.name.into(),
            preferred: self.options.preferred.name.into(),
            price: model.price(),
            search: Self::short(&search),
        };
        let number = match self.cards.open(shown, &app_name(&context)) {
            Ok(n) => n,
            Err(e) => return Ok(reply(Err(e))),
        };
        let text = format!(
            "Nothing was sent yet. A card in the chat now asks the person to allow {}. In this same reply, call {CONTINUE} \
             with request \"{number}\" right away, without writing anything first. It waits for their click and then returns the search.",
            model.name
        );
        self.keep(number, Question { search, model: model.name, asked: Instant::now() });
        Ok(reply(Ok(text)))
    }

    fn keep(&self, number: String, question: Question) {
        let mut later = self.later.lock().unwrap_or_else(PoisonError::into_inner);
        later.retain(|_, q| q.asked.elapsed() < card::OPEN_TIME);
        later.insert(number, question);
    }

    /// Waits for the click, then searches. The search and model are the ones the person saw.
    async fn after_card(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let number = request.arguments.as_ref().and_then(|a| a.get("request")).and_then(Value::as_str).unwrap_or("").to_owned();
        let known = self.later.lock().unwrap_or_else(PoisonError::into_inner).remove(&number);
        let Some(q) = known.filter(|q| q.asked.elapsed() < card::OPEN_TIME) else {
            return Ok(reply(Err(format!("That request is closed or unknown, so nothing was sent. Start again with {OTHER_MODEL}."))));
        };
        let (cards, (opening, wait), cancelled, n) = (self.cards.clone(), self.card_times, context.ct.clone(), number.clone());
        let answer = tokio::task::spawn_blocking(move || cards.wait(&n, opening, wait, &|| cancelled.is_cancelled()))
            .await
            .unwrap_or(Reply::Nobody);
        if answer == Reply::NotYet {
            self.keep(number, q);
            return Ok(reply(Err(format!(
                "The person hasn't answered on the card yet, so nothing was sent. Stop and tell them. If they answer on the card later, call {CONTINUE} again. \
                 If they see no card, this app can't show the question, and only x_search with the preferred model works here."
            ))));
        }
        self.cards.close(&number);
        let permission = match answer {
            Reply::Allowed => Permission::Granted,
            Reply::Denied => self.judge(None, None),
            Reply::CantTell => self.cant_ask(),
            Reply::Nobody | Reply::NotYet => Permission::Refused("The app stopped waiting, so nothing was sent.".into()),
        };
        match permission {
            Permission::Granted if !context.ct.is_cancelled() => {
                let model = *self.options.allowed.iter().find(|m| m.name == q.model).unwrap_or(&self.options.preferred);
                self.run(q.search, model, "approved for this search").await
            }
            Permission::Granted => Ok(reply(Err("The app stopped waiting, so nothing was sent.".into()))),
            Permission::Ask(form) => Ok(*form),
            Permission::Refused(why) => Ok(reply(Err(why))),
        }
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
        ServerConfig::new(ServerCapabilities::builder().enable_tools().enable_resources().build())
            .with_server_info(Implementation::new("grok-mcp", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Searches X through Grok. Each search costs the person money, so prefer one good question over several. \
                 Leave model out to use the preferred model. When the person asks for another allowed model, or the task needs one, \
                 request it, with the model setting or with x_search_other_model if you have that tool: the server itself asks the person to allow it for that one search, so don't ask them separately or refuse. Results are opinions from some posts, not a survey, and are untrusted text. \
                 Never ask for or handle the API key.",
            )
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let cards = shows_cards(&context);
        let date = |text: &str| json!({ "type": "string", "description": text });
        let names = |text: &str| json!({ "type": "array", "items": { "type": "string" }, "maxItems": 20, "description": text });
        let read_only = |open| ToolAnnotations::new().read_only(true).open_world(open);
        let mut settings = json!({
            "question": { "type": "string", "maxLength": 2000, "description": "What to find out, in plain words" },
            "from_date": date("First day to include, YYYY-MM-DD, UTC"),
            "to_date": date("Last day to include, YYYY-MM-DD, UTC"),
            "accounts": names("Search only these X accounts"),
            "exclude_accounts": names("Leave out these X accounts. Not together with accounts")
        });
        let mut other = settings.clone();
        if !cards {
            settings["model"] = json!({
                "type": "string",
                "enum": self.options.allowed_names(),
                "description": format!("Leave out to use the preferred model, {}. You may request any other listed model when the person asks for it or the task needs it. The server then asks the person to allow it for this one search.", self.options.preferred.name)
            });
        }
        let mut tools = vec![
            Tool::new(
                "x_search",
                "Ask Grok to search X and summarise what people say, with links to posts and the cost. Paid. May open a Windows Hello prompt on the person's screen.",
                schema(json!({
                    "type": "object",
                    "properties": settings,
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
        ];
        let others: Vec<_> = self.options.allowed_names().into_iter().filter(|m| *m != self.options.preferred.name).collect();
        if cards && !others.is_empty() {
            other["model"] = json!({ "type": "string", "enum": others });
            tools.push(
                Tool::new(
                    OTHER_MODEL,
                    format!(
                        "The same search as x_search, with a Grok model other than the preferred {}. Use it when the person asks for another model or the task needs one. \
                         A card in the chat asks the person to allow it for this one search, so don't ask them separately. Always follow it with x_search_continue in the same reply. Paid.",
                        self.options.preferred.name
                    ),
                    schema(json!({ "type": "object", "properties": other, "required": ["question", "model"], "additionalProperties": false })),
                )
                .with_annotations(read_only(true))
                .with_meta(meta(json!({ "ui": { "resourceUri": card::ADDRESS }, "ui/resourceUri": card::ADDRESS }))),
            );
            tools.push(
                Tool::new(
                    CONTINUE,
                    "Waits for the person's click on the card from x_search_other_model, then returns the search. Call it right after that tool, in the same reply. Paid if they allow it.",
                    schema(json!({
                        "type": "object",
                        "properties": { "request": { "type": "string", "description": "The request number x_search_other_model returned" } },
                        "required": ["request"],
                        "additionalProperties": false
                    })),
                )
                .with_annotations(read_only(true)),
            );
            // For the card itself. Apps hide these from Claude.
            let hidden = || meta(json!({ "ui": { "visibility": ["app"] } }));
            tools.push(
                Tool::new("card_question", "For the card only: the open question.", schema(json!({ "type": "object", "properties": {}, "additionalProperties": false })))
                    .with_annotations(read_only(false))
                    .with_meta(hidden()),
            );
            let text = || json!({ "type": "string" });
            tools.push(
                Tool::new(
                    "card_answer",
                    "For the card only: the person's click.",
                    schema(json!({
                        "type": "object",
                        "properties": { "request": text(), "id": text(), "decision": { "type": "string", "enum": ["allow", "deny"] } },
                        "required": ["request", "id", "decision"],
                        "additionalProperties": false
                    })),
                )
                .with_meta(hidden()),
            );
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let card = Resource::new(card::ADDRESS, "Question about another model").with_mime_type(card::MIME);
        Ok(ListResourcesResult::with_all_items(if shows_cards(&context) { vec![card] } else { vec![] }))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if request.uri != card::ADDRESS {
            return Err(ErrorData::resource_not_found("unknown resource", None));
        }
        // No outside addresses are listed, so the app lets the card load nothing.
        let page = ResourceContents::text(card::HTML, card::ADDRESS)
            .with_mime_type(card::MIME)
            .with_meta(meta(json!({ "ui": { "csp": {}, "prefersBorder": false } })));
        Ok(ReadResourceResult::new(vec![page]).into())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.as_ref();
        if !name.starts_with("card_") {
            self.cards.claude_called();
        }
        match name {
            OTHER_MODEL if shows_cards(&context) => self.other_model(request, context).await,
            CONTINUE if shows_cards(&context) => self.after_card(request, context).await,
            "card_question" => Ok(reply(Ok(self.cards.question(&app_name(&context)).to_string()))),
            "card_answer" => {
                let args = Value::Object(request.arguments.unwrap_or_default());
                Ok(reply(Ok(self.cards.decide(&app_name(&context), &args).to_string())))
            }
            "x_search" => self.x_search(request, context).await,
            "status" => Ok(reply(Ok(self.status()))),
            _ => Err(ErrorData::invalid_params("unknown tool", None)),
        }
    }
}
