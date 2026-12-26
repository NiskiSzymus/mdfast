# MDFast AI Bridge

AI Bridge lets a local MCP client open an existing Markdown file or send Markdown from a conversation to a new editable tab. The editor and the companion run on the same desktop. MDFast does not call a model or require an API key. The agent you choose may send shared information to its provider.

## Install or remove the companion

- **Windows setup** offers an unchecked **Install MDFast AI Bridge** task. To add it later, run the matching `mdfast-ai-<version>-setup-x64.exe` and select the folder containing `mdfast.exe`.
- **Portable Windows, Linux and macOS** users can extract the matching `-ai` archive. Place the trusted `mdfast-mcp` executable next to `mdfast` and preserve execute permissions. Use the same release for both programs.
- **Source builds** use `cargo build --release --locked -p md-app -p md-mcp`. Omit `-p md-mcp` in a clean output directory for the standalone editor. Run `./packaging/windows/build-installers.ps1 -Version 0.4.0` with the workspace version and Inno Setup 6 to package both Windows installers.

Restart the editor after installing. The status bar shows **AI Integrations** only with the companion installed. The command palette also contains **AI: Integrations and Workspace**. The first request or opening the panel starts a local worker. Each configured agent can start a separate MCP stdio process.

To remove AI, disconnect clients first, then close the editor and MCP clients. In Windows **Installed apps**, uninstall **MDFast AI Bridge**. The uninstaller attempts to remove unchanged registrations managed by this executable. It preserves custom entries, history, documents, file associations and the editor. Removing the editor separately leaves the companion installed but unable to open files until the editor returns. For portable builds delete only the companion after disconnecting it.

## Connect a client

Open **AI Integrations → Manage agents and automation**. Choose **Connect**, check the displayed user configuration path and confirm. Restart the client to load the server and its instructions. Use the same screen to disconnect it. A configured entry means the local settings were verified. It does not imply a running session.

| Client | Default user configuration |
| --- | --- |
| [Codex](https://developers.openai.com/codex/mcp/) | `~/.codex/config.toml` |
| [Claude Code](https://code.claude.com/docs/en/mcp) | `~/.claude.json` |
| [Antigravity](https://antigravity.google/docs/mcp/) | `~/.gemini/config/mcp_config.json` |

Keep the client closed while changing its settings. The editor uses its own environment to resolve user directories. For a different profile or another client, use **Copy generic MCP configuration** and register the indicated executable as a local stdio server. Existing custom `mdfast` entries are left alone. Generic registrations require manual removal. The manager supports standard JSON and TOML files, and skips symbolic links. It can reformat JSON.

## Open documents

Start with “Open this implementation plan in MDFast.” The agent should use the known absolute path, including paths in its own artifact directory, or send the Markdown directly. MDFast never scans private agent storage. Local regular `.md` and `.markdown` files and scratch documents up to 1 MiB are supported. Save edits to the original with Ctrl+S or choose a destination for a scratch tab.

The default mode is on demand. **Auto-open plans**, **Auto-open task lists** and **Auto-open walkthroughs** update the instructions sent at MCP initialization. Restart the client after changing them. Clients may ignore instructions or block tools in restricted modes. You can always ask explicitly. No file watcher automatically publishes a document.

## Review a plan

Enable **Enable plan reviews** separately. Open a new document with kind `implementation_plan` or ask the agent to call `mdfast_request_review` for the document. The agent receives a document ID and can check `mdfast_get_review_status`. Pending reviews do not block an MCP connection. Ask the agent to check again when ready if it has stopped. A decision does not authorize shell commands.

1. Select a passage and press Ctrl+Shift+M. Type a comment and press Enter to save a local draft, or Esc to cancel. **Send comments & request changes** shares comments and quoted selections with the originating session.
2. **Approve decision only** shares a decision. **Approve & share full snapshot** also exposes the current buffer, including unsaved edits. The agent can read that snapshot and compare the last two shared snapshots. **Stop sharing snapshot** revokes future reads. It cannot retract data already delivered.
3. **Compare revisions** opens a unified diff. **Side by side** opens a two-column text preview. Apply or skip the first change repeatedly, apply the full proposal or discard it. Review changes in the editor before saving to disk. A subsequent edit invalidates approval.
4. **Detach** removes the live session link while keeping the tab open. Closing a tab ends its link. A new agent process gets a new identity. Detach an old session before reconnecting the same file.

The back arrow returns to AI Integrations. The X hides the panel and keeps the document attached. Reopen it from the status bar and select the document. Dimmed actions become available when there are revisions to compare or a shared snapshot to revoke. Use the arrows beside **Restore snapshot** to choose a version, then click the label to restore it.

Review tools operate only on documents attached to the current session. Ordinary tabs are not listed. Local software running as the same OS user is part of the trust boundary. Only install a companion you trust. Client names are supplied by the client.

## Recovery

The editor keeps its normal session and scratch recovery. AI Bridge also keeps local review snapshots at review actions, including drafts and submitted quotes, under `mdfast/ai` in the user configuration directory. The default limits are 20 snapshots per document, 100 history entries, 100 MiB and 30 days. Cleanup runs on bridge startup and save. Use **Local history** to recover a copy or delete an entry. **Disable local history** stops further archive writes without erasing existing files. Recovered reviews do not restore credentials or grant an agent access.

If the editor cannot reach the worker, check that both executables are from the same build and that a stale editor instance is not running. Reopen **AI Integrations**, reconnect the client if needed and restart it. For a local Windows smoke test after a workspace build, run `pwsh -File packaging/windows/test-bridge.ps1`. It starts the native editor with an isolated session and uses a local test client.
