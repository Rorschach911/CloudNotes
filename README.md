<div align="center">
  <img src="apps/cloudnotes/src/assets/logo.png" width="88" alt="CloudNotes logo" />
  <h1>CloudNotes</h1>
  <p>Write offline in a private vault, or open the same notebook on your devices through a server you control.</p>
  <p><strong>English</strong> · <a href="docs/README.zh-CN.md">简体中文</a> · <a href="#run-your-own-server">Docker</a> · <a href="#build-the-clients">Native builds</a></p>
</div>

![CloudNotes desktop editor showing an aurora field journal, folders and a checklist](docs/images/desktop.png)

*The screenshots show the Misty Aurora (雾紫极光) theme with sample notes. The current interface is in Chinese.*

## Choose where your notes live

The macOS, Windows, iOS and Android clients share a startup screen. The browser opens the server sign-in page directly.

| | Local vault | Server connection |
|---|---|---|
| Where notes live | On this device | On your server, with an encrypted per-device copy of ordinary workspaces |
| How to open them | Unlock with the local vault credentials | Sign in to open the server vault |
| Offline editing | Available | Available in native clients after the first sync. Browsers require a connection |
| Other devices | Optional encrypted WebDAV or S3 sync | Open the same server and sign in with the same account |
| Backup | Export the workspace | Personal exports and administrator-managed site backups |

<div align="center">
  <img src="docs/images/connection.png" alt="Startup screen with local and server modes" width="64%" />
  <img src="docs/images/mobile.png" alt="The field journal in the narrow-screen editor" width="23%" />
</div>

Select **本地使用** to create or unlock a local vault. Select **连接服务器** to enter a server address like `https://notes.example.org`. Test the connection, then sign in. You can save several addresses and choose whether to reconnect at launch. Over HTTPS or loopback, the native app automatically downloads ordinary workspaces, history and attachments. Wait for the first sync to finish. Set a device PIN under **离线同步** to reopen the encrypted cache after restarting without a network connection. Independently protected workspaces require an online unlock.

Edits are saved locally and sent in batches when the connection returns. The native client encrypts the session credential with the device cache. If the session expires or the server locks it, sign back in to the same account to resume syncing. Signing out of an unlocked cache removes it and is blocked while edits are pending. See the [offline guide](docs/Reliability.md#服务器离线模式) for recovery and conflict handling.

Use **切换模式或服务器** on the lock screen or in Settings to switch. The two vaults stay separate. Switching does not copy, merge or upload local notes. WebDAV and S3 are storage options for local sync, with a different protocol from the CloudNotes server.

## Try it with a real note

New vaults include three editable guides. Start a travel journal, press `/` to add a checklist, and type `[[` to link a packing list. Find the original entry later through a backlink or full-text search. You can edit, move or delete the guides.

- Organize pages into folders and workspaces. Keep two notes open side by side, review snapshots, or restore a page from the trash.
- Use database views to track structured information. Export documents or save an encrypted workspace archive.
- Insert an image inline or attach the original file. Uploaded videos stay as attachments. Supported video links play in the note when the provider and network allow it.
- Pick a light, reading, dark or Misty Aurora theme, or follow the device appearance.

Open **检查器 → 信息 → 历史版本** to compare or restore document content. Tap the trash icon at the top of a document or choose **文档树 → 更多操作 → 移至回收站** to move the page and its children to the trash. You can restore them for 30 days. Permanent deletion removes the page and its history. Locked workspaces catch up on expiry when reopened. Server administrators can [set a per-document limit](docs/Docker.md#版本留存与回收站) of 1–1000 versions under **账号管理 → 版本留存**.

## Run your own server

One Linux container serves the Web app and the client API, stores encrypted workspaces and runs backup jobs. It runs on **AMD64** and **ARM64** Docker hosts, including Synology NAS systems. The native clients do not host the multi-user service.

For a **new installation** from this checkout, install Docker Compose and OpenSSL. Build locally if you do not have access to the private container registry.

```sh
sh scripts/init-web.sh
docker build -t cloudnotes-server:local .
CLOUDNOTES_IMAGE=cloudnotes-server:local docker compose up -d --pull never
docker compose ps
```

1. Open [CloudNotes on this machine](http://127.0.0.1:8080). Sign in as `admin` with the generated `CLOUDNOTES_PASSWORD` from `.env` and answer the addition challenge.
2. Set a six-digit PIN and save the 24 recovery words offline. They are displayed once. Use **Settings → Account management** to change the initial login password and add users.
3. For LAN or VPN access, set `CLOUDNOTES_LISTEN` in `.env` to a private address on the Docker host, for example `192.168.1.10:18080`. Run the same Compose command again. Enter `http://192.168.1.10:18080` in the app. Use the server root without a path.
4. HTTP carries credentials and notes in cleartext. Limit it to a trusted network. For Internet access, use a trusted HTTPS reverse proxy and set `CLOUDNOTES_SECURE_COOKIE=true`. The server can read the vault while you use it. Only connect to a server you trust.

**Upgrading an existing installation?** Keep the original installation key, data volume, project name and mount paths. Back up the data and configuration before replacing the image. Changing the installation key can make existing data inaccessible. For a local image, keep the same image override on future Compose runs or set `CLOUDNOTES_IMAGE` in `.env`.

[Docker, offline bundles and NAS upgrades](docs/Docker.md) · [Backup and restore](docs/Backups.md) · [Terminal client](docs/Terminal.md)

## Accounts and access

| Who | Controls |
|---|---|
| Each user | Their own username, password, Authenticator enrollment, signed-in devices, vault settings, exports and personal MCP access |
| Initial administrator | Account creation and suspension, quotas, login resets, device revocation across accounts, and encrypted site backups |
| Docker host operator | Network exposure, image selection, installation key, data mounts and offline restore |

Server accounts support a password, Authenticator and a portable login key. Choose one or require two together. Completing sign-in opens the vault. Enter your PIN after a manual or idle lock, recovery sign-in, credential reset or the first upgrade of an existing PIN vault. The server stores an encrypted unlock credential. Anyone with the installation key and complete server data can access standard workspaces. Local mode uses the PIN alone. New passwords require at least 12 characters and three of uppercase letters, lowercase letters, digits and punctuation. Existing vaults require one-time migration with the old master password or the full recovery kit. See [account security](docs/Docker.md#账号管理) and [email setup](docs/Email.md). Keep recovery words and the server installation key separately from backups. A recovery phrase cannot reconstruct missing files.

Admins can schedule daily encrypted backups and retain up to 90 copies. Move copies off the host and verify a restore in an empty directory before relying on them.

### Connect an MCP client to your server account

![Personal MCP settings with the workspace, lifetime and permissions](docs/images/mcp.png)

1. Sign in to CloudNotes and unlock the workspace you want to share. Open **Settings → Account management → Personal MCP**.
2. Select one workspace, a lifetime from **1 minute to 365 days** and one or more permissions. The default is **30 minutes with read access**.
3. Generate the token. Save it in a trusted [Streamable HTTP](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports) client's secret manager. It appears only once. Use the server's `/mcp` URL with the header `Authorization: Bearer <token>`. Prefer HTTPS. Plain HTTP exposes tokens and notes in transit.

| Permission | Tools | Access |
|---|---|---|
| Read | `list_pages`, `search_notes`, `read_page` | List up to 100 pages, search up to 20 matches or read up to 32,768 characters from a visible page |
| Write | `create_page`, `append_text` | Create pages or append plain text to a known page. No overwrites or deletes |
| Export | `export_page` | Return one page as Markdown (64 KiB limit). Excludes attachments and linked content |

**The server keeps working when all apps are closed.** Locking a vault, signing out or restarting the container leaves this grant in effect. Each account has one active token. Replacing or revoking it, changing the login password or PIN, changing two-factor authentication or disabling the account invalidates it. Restoring a CloudNotes site backup requires a new token.

The server binds each grant to the account ID and selected workspace. Even an administrator's token has no access to other accounts. Tools exclude locked and trashed pages and their descendants. They cannot run system commands, access arbitrary files or URLs, or manage the server. Export alone reveals the requested page's contents, and anyone with read access can copy text. Grant only the permissions you need.

The desktop app's local MCP listener is separate and binds to loopback only.

## Build the clients

Use Node.js 22, pnpm 10, stable Rust and the [platform prerequisites for Tauri](https://v2.tauri.app/start/prerequisites/).

```sh
pnpm install --frozen-lockfile
pnpm tauri:dev
# Run on the target desktop operating system
pnpm tauri:build
```

For iOS and Android, the [native build guide](docs/NativeBuild.md) covers SDKs, project initialization, signing and device checks. A source target does not imply that a signed installer is available.

```sh
pnpm test
pnpm build
cargo test --workspace --locked
node --test apps/cloudnotes/src-tauri/mobile-bridges/native.test.mjs
```

| Source | Purpose |
|---|---|
| [Client](apps/cloudnotes) | Shared React UI and Tauri host |
| [Editor](packages/editor) | TipTap blocks, links, tables and media |
| [Server](apps/server) | HTTP sessions, account policy, MCP and backup jobs |
| [Rust crates](crates) | Vaults, encrypted storage, search, sync and import/export |

[Local vault security](docs/LocalSecurity.md) · [Architecture and design notes](docs) · [Container workflow](.github/workflows/docker-publish.yml)
