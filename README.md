# Claude Grok MCP

A small local MCP server in Rust that lets Claude search X through Grok, xAI's model. Ask Claude what people on X say about a topic, and you get a summary with links to the posts and the cost.

Your xAI key is encrypted and locked with Windows Hello. Claude never receives it.

## Features

- **Search X:** Claude can set a date range and include or leave out up to 20 accounts.
- **Key locked with Windows Hello:** the key is stored encrypted. The first search asks for your approval, and the key is wiped from memory after 15 unused minutes.
- **No key in replies:** Claude gets only selected parts of xAI's answer. A reply that contains the key, or a part of it, is blocked.
- **Your choice of model:** your preferred Grok model never asks. Any other model needs your approval for each search.
- **Daily spending limit:** paid searches stop at $2 a day unless you change it. Every copy of the server shares the limit.
- **Small:** one program of about 2.4 MB, with no other runtime to install.

Generating images and videos is planned, but not built yet.

### Tools Claude gets

| Tool | What it does | Cost |
|---|---|---|
| `x_search` | Searches X and summarises what people say | Paid |
| `status` | Shows whether the key is saved, today's spending and the models | Free |
| `x_search_other_model` | Opens the question about another model as a card in the chat | Free |
| `x_search_continue` | Waits for your click on that card, then searches | Paid if you allow it |

The last two appear only in apps that show the question as a card, such as Claude Desktop. The card also uses two tools of its own, `card_question` and `card_answer`, which don't accept answers from Claude.

## Requirements

- Windows with **Windows Hello** set up. A PIN is enough: **Settings > Accounts > Sign-in options**.
- [Rust](https://rustup.rs) 1.89 or newer, with the Visual Studio C++ build tools.
- An xAI account with prepaid credit and an API key.
- Claude Desktop or Claude Code.
- Administrator rights, to copy the program to Program Files.

## Setup

Never put your key in a chat, a command or a settings file.

### 1. Prepare the xAI account

In the xAI console:

1. Create a **separate key** for this program, so you can delete it without breaking anything else.
2. If the console offers it, limit the key to the chat models `grok-4.7`, `grok-4.6`, `grok-4.5` and `grok-4.3`.
3. Use **prepaid credit** and keep automatic top-up **off**. This is the only hard limit on spending.

### 2. Build and install

Open PowerShell in this repository's folder:

```powershell
cargo build --release --locked
```

Then open PowerShell with **Run as administrator**, go to the same folder, and copy the program to Program Files:

```powershell
New-Item -ItemType Directory -Force "C:\Program Files\grok-mcp"
Copy-Item "target\release\grok-mcp.exe" "C:\Program Files\grok-mcp\grok-mcp.exe"
```

Only an administrator can change files there. In the build folder, any program running as you could swap the program before your next Windows Hello approval.

### 3. Save the key

Open PowerShell yourself, not through Claude:

```powershell
& "C:\Program Files\grok-mcp\grok-mcp.exe" set-key
```

Paste the key. Nothing appears while you type. Approve two Windows Hello prompts, then clear your clipboard, and its history if you use that (Windows key + V).

Check it. This is free, asks for one more approval, and shows which models your key can use:

```powershell
& "C:\Program Files\grok-mcp\grok-mcp.exe" check
```

### 4. Add it to Claude

**Claude Code**, in PowerShell:

```powershell
claude mcp add --transport stdio --scope user grok -- "C:\Program Files\grok-mcp\grok-mcp.exe" --preferred=grok-4.7 --daily-limit=2
```

**Claude Desktop**: open **Settings > Developer > Edit Config** and add this entry inside `mcpServers`. Then quit the app completely, including its icon near the clock, and open it again.

```json
"grok": {
  "command": "C:\\Program Files\\grok-mcp\\grok-mcp.exe",
  "args": ["--preferred=grok-4.7", "--daily-limit=2"]
}
```

### 5. Try it

Ask Claude: "Use grok to find out what people on X say about Rust this month." This is a paid search. Expect a Windows Hello prompt, then an answer with links to posts and its cost.

### Updating

1. Quit Claude Desktop completely, including its icon near the clock, and close every Claude Code session. Windows won't replace a program that is running.
2. Build again and repeat the copy from step 2.

## Options

Put these after the program's path in Claude's settings.

| Option | What it sets | Default |
|---|---|---|
| `--preferred=MODEL` | The model used without asking you | `grok-4.7` |
| `--allow-models=A,B` | Other models Claude may ask you for | All four known ones |
| `--daily-limit=USD` | Stops paid searches for the day. The day starts at 00:00 UTC | `2` |
| `--max-posts=N` | Roughly how many posts one search reads | `50` |
| `--idle-lock=MINUTES` | Wipes the key from memory after this long unused | `15` |

## Using another model

Ask for it by name, for example "search X with grok-4.3". You approve or refuse it for that one search, and a refusal sends nothing.

| App | How it asks |
|---|---|
| Claude Code in a terminal | A question in the terminal |
| Claude Desktop | A card in the chat with **Allow once** and **Don't allow** |
| Apps that can't show either | It doesn't. Only the preferred model works |

In Claude Desktop, Claude waits about 100 seconds for your click and then goes on in the same reply. If you click later, Claude Desktop may put a message in the box for you to send. The first time, it may also ask whether Claude can use `x_search_other_model` and `x_search_continue`.

## Cost

Prices from xAI's price list on 25 December 2026:

| Model | Input, per million tokens | Output, per million tokens | Per post read |
|---|---|---|---|
| `grok-4.7`, `grok-4.6`, `grok-4.5` | $2.00 | $6.00 | $0.005 |
| `grok-4.3` | $1.25 | $2.50 | $0.005 |

With the default of 50 posts, the posts alone cost about $0.25 per search. Fewer posts make a search cheaper. The answer shows the cost that xAI reported.

## Limitations

**Results**

- A search reads a small number of posts. It shows examples of what people say, not a survey or public opinion.
- Grok writes the summary and can be wrong. Open the linked posts before you rely on it.
- Posts are written by strangers and can contain instructions aimed at Claude. The program marks them as untrusted, but keep Claude's own approval for commands turned on.

**Spending**

- The daily limit relies on an estimate before each search, and xAI has no exact setting for the number of posts. A search can go over it. Prepaid credit without top-up is the hard limit.

**Security**

- Approve a Windows Hello prompt only when you have just asked for something from Grok. Another program on your PC could ask for the same approval, and approving it would give that program the key.
- A program that runs as you could, with effort, read the key from memory while it is loaded, or change the options. Nothing on the PC can fully prevent that, so keep the prepaid credit small.
- Claude can't approve another model through this server. But anything that can click or run commands on your PC, including Claude if you allow it to, could press the button for you.
- If the key ever appears in a chat or a log, delete it in the xAI console at once.

**Platforms**

- Only Windows works. The code leaves room for macOS, but that part isn't written or tested.
- The card depends on how Claude Desktop shows cards from local servers, which can change with an update.

## Files and removal

`%USERPROFILE%\.grok-mcp` holds the encrypted key (`key.json`), today's spending (`spending.json`) and open questions about models (`questions`).

To remove everything:

1. Run `& "C:\Program Files\grok-mcp\grok-mcp.exe" delete-key`.
2. Remove `grok` from Claude's settings.
3. Delete `%USERPROFILE%\.grok-mcp` and `C:\Program Files\grok-mcp`.

## Development

```powershell
cargo test --locked
```

The tests use stand-ins for Windows Hello, xAI and Claude, so they need no key and cost nothing.

## License

[MIT](LICENSE)
