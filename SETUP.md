# Setting up grok-mcp on Windows

You do steps 1, 3 and 5 yourself, and the administrator part of step 2. Your key never goes into a chat, a command or a settings file.

## 1. Prepare the xAI account

In the xAI console:

1. Create a **separate key** for this program, so you can delete it without breaking anything else.
2. Limit the key to what it needs if the console offers it: the chat models `grok-4.7`, `grok-4.6`, `grok-4.5` and `grok-4.3`.
3. Use **prepaid credit** and keep automatic top-up **off**. This is the only hard limit on spending. The program's own daily limit works from estimates.

## 2. Build and install

```powershell
cd C:\Users\Wadim\Desktop\claude_grok_mcp
cargo build --release --locked
```

Then open PowerShell with **Run as administrator** and copy the program to Program Files:

```powershell
New-Item -ItemType Directory -Force "C:\Program Files\grok-mcp"
Copy-Item "C:\Users\Wadim\Desktop\claude_grok_mcp\target\release\grok-mcp.exe" "C:\Program Files\grok-mcp\grok-mcp.exe"
```

Only an administrator can change files there. In the build folder, any program running as you could swap the program before your next Windows Hello approval.

**Repeat the copy after every rebuild.** Quit Claude Desktop completely, including its icon near the clock, and close every Claude Code session first, because Windows won't replace a program that is running.

## 3. Save the key

Open PowerShell yourself, not through Claude:

```powershell
& "C:\Program Files\grok-mcp\grok-mcp.exe" set-key
```

Paste the key. Nothing appears while you type. Approve two Windows Hello prompts, then clear your clipboard, and its history if you use that (Windows key + V).

Check it. This is free, asks for one more approval, and shows which models your key can use:

```powershell
& "C:\Program Files\grok-mcp\grok-mcp.exe" check
```

## 4. Add it to Claude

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

## 5. Try it

Ask Claude: "Use grok to find out what people on X say about Rust this month." This is a paid search. Expect a Windows Hello prompt, then an answer with links to posts and its cost.

Then ask for the same with `grok-4.3`. You should be asked first, and saying no should send nothing:

- An app that supports questions from servers, such as Claude Code in a terminal, shows the question itself.
- In other apps, a small window called **Grok: use another model?** opens with **Allow once** and **Don't allow**. Closing it, or not answering within two minutes, means no.

A yes covers that one search. The preferred model never asks.

## Options

| Option | What it sets | Default |
|---|---|---|
| `--preferred=MODEL` | The model used without asking you | `grok-4.7` |
| `--allow-models=A,B` | Other models Claude may ask you for | All four known ones |
| `--daily-limit=USD` | Stops paid calls for the day. The day starts at 00:00 UTC | `2` |
| `--max-posts=N` | Roughly how many posts one search reads. xAI has no exact setting | `50` |
| `--idle-lock=MINUTES` | Wipes the key from memory after this long unused | `15` |

## Staying safe

- **Approve a Windows Hello prompt only when you have just asked for something from Grok.** Another program on your PC could ask for the same approval, and approving it would give that program the key.
- A program that runs as you could, with effort, read the key from memory while it is loaded, or change these options. Nothing on the PC can fully prevent that, so keep the prepaid credit small.
- Claude can't answer the model question through this program. But anything that can click or run commands on your PC, including Claude if you allow it to, could press the button in the window. The daily limit applies either way.
- Posts are written by strangers. The program marks them as untrusted, but keep Claude's own approval for commands turned on.
- If the key ever appears in a chat or a log, delete it in the xAI console at once.

## Where things are kept

`C:\Users\Wadim\.grok-mcp\` holds the encrypted key (`key.json`) and today's spending (`spending.json`). To remove everything, run `grok-mcp.exe delete-key`, remove `grok` from Claude's settings, and delete that folder and `C:\Program Files\grok-mcp`.
