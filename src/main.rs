mod budget;
mod card;
mod dates;
mod files;
mod grok;
mod options;
mod platform;
mod search;
mod secret;
mod server;
#[cfg(test)]
mod testing;
mod vault;

use std::io::IsTerminal;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use rmcp::ServiceExt;
use zeroize::Zeroizing;

use budget::Budget;
use card::Cards;
use grok::Grok;
use options::Options;
use platform::SystemApprover;
use search::Searcher;
use secret::Key;
use server::GrokServer;
use vault::Vault;

const HELP: &str = "grok-mcp: lets Claude search X through Grok. Claude starts it; you don't need to.

Run these yourself, in your own terminal:
  grok-mcp set-key      Save your xAI API key, locked with Windows Hello
  grok-mcp delete-key   Remove the saved key
  grok-mcp check        Test Windows Hello, the key and the models. Free

Options for the command in Claude's settings:
  --preferred=MODEL     Used without asking you (grok-4.7)
  --allow-models=A,B    Other models Claude may ask you for (all known ones)
  --daily-limit=USD     Stop paid calls for the day at this amount (2)
  --max-posts=N         About how many posts to read per search (50)
  --idle-lock=MINUTES   Wipe the key from memory after this long unused (15)

Never put your key in an option, a settings file or a chat.
";

fn searcher(options: &Options) -> Result<Searcher, String> {
    let folder = files::data_folder().ok_or("your user folder was not found")?;
    Ok(Searcher {
        vault: Vault::new(Box::new(SystemApprover), &folder, options.idle_lock),
        budget: Budget::new(&folder, options.daily_limit),
        grok: Grok::new(),
        max_posts: options.max_posts,
    })
}

fn set_key(vault: &Vault) -> Result<(), String> {
    if !std::io::stdin().is_terminal() {
        return Err("set-key must be run by a person in a terminal".into());
    }
    if !vault.is_set_up() {
        return Err(platform::ApprovalError::NotSetUp.message().into());
    }
    if vault.is_saved() {
        println!("This replaces the key you saved before.");
    }
    println!("Paste your xAI API key and press Enter. It stays invisible while you type.");
    let typed = rpassword::prompt_password("Key: ").map(Zeroizing::new).map_err(|_| "the key could not be read")?;
    let key = Key::parse(&typed).ok_or("that doesn't look like an xAI key, which starts with xai-. Nothing was saved")?;
    println!("Approve the two Windows Hello prompts.");
    vault.save(&key).map_err(|e| e.message())?;
    println!("Saved. Now clear your clipboard, and its history if you use that (Windows key + V).");
    Ok(())
}

fn check(searcher: &Searcher, options: &Options) -> Result<(), String> {
    if !searcher.vault.is_set_up() {
        return Err(platform::ApprovalError::NotSetUp.message().into());
    }
    println!("Windows Hello is set up.");
    let key = searcher.vault.unlock().map_err(|e| e.message())?;
    println!("The saved key opens.");
    let models = searcher.grok.models(&key).map_err(|e| e.check_message())?;
    println!("xAI accepts the key.");
    for model in &options.allowed {
        // Only our own names are printed, never xAI's text.
        let offered = models.iter().any(|m| m == model.name);
        println!("  {}: {}", model.name, if offered { "available" } else { "NOT listed for this key" });
    }
    Ok(())
}

fn serve(options: Options, searcher: Searcher) -> Result<(), String> {
    let folder = files::data_folder().ok_or("your user folder was not found")?;
    let searcher = Arc::new(searcher);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|_| "could not start")?;
    let result = runtime.block_on(async {
        let idle = searcher.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                idle.vault.wipe_if_idle();
            }
        });
        let service = GrokServer::new(options, searcher.clone(), Cards::new(&folder))
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|_| "Claude did not complete the connection")?;
        service.waiting().await.map_err(|_| "the connection stopped unexpectedly")
    });
    // A search still running keeps its reserved cost counted. Don't wait for it, or for standard input.
    runtime.shutdown_background();
    result.map(|_| ()).map_err(str::to_owned)
}

fn run(args: &[String]) -> Result<(), String> {
    let command = args.first().map(String::as_str).unwrap_or("");
    let (command, rest) = if command.starts_with("--") && command != "--help" || command.is_empty() {
        ("serve", args)
    } else {
        (command, &args[1..])
    };
    let options = Options::parse(rest)?;
    let searcher = searcher(&options)?;
    match command {
        "serve" if std::io::stdin().is_terminal() => {
            print!("{HELP}");
            Ok(())
        }
        "serve" => serve(options, searcher),
        "set-key" => set_key(&searcher.vault),
        "delete-key" => {
            searcher.vault.delete().map_err(|e| e.message())?;
            println!("The saved key was removed. To make it useless everywhere, delete it in the xAI console too.");
            Ok(())
        }
        "check" => check(&searcher, &options),
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        _ => Err("unknown command. Run grok-mcp help to see them".into()),
    }
}

fn main() -> ExitCode {
    // The usual crash message and crash dump could hold data from memory.
    std::panic::set_hook(Box::new(|_| {
        eprintln!("grok-mcp: internal error");
        std::process::exit(101);
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("grok-mcp: {e}");
            ExitCode::FAILURE
        }
    }
}
