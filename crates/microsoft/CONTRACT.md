# Microsoft on the native desktop

The native service owns one `inlark_microsoft::MicrosoftAuth` per open profile. Its public methods use the desktop JSON boundary and return `Result<serde_json::Value, String>` unless otherwise specified.

- `MicrosoftAuth::new() -> Result<Self, String>`
- `async start(&self, email: &str)` returns `{id,url}`. Settings opens the authorization URL in the system browser. The service listens on an ephemeral IPv4 loopback port, checks the returned state, and redeems the code with its private S256 PKCE verifier. The listener and exchange expire after ten minutes. Starting another sign-in or cancelling interrupts either flow.
- `async start_device(&self, email: &str)` returns `{id,url,userCode,expiresIn}` when an API caller explicitly requests device authorization with `startMicrosoftSignIn([email,"device"])`.
- `async finish(&self, id: &str)` awaits the callback or polls the device authorization and returns the desktop `MicrosoftSignInResult` shape. A successful result contains only grant ID, personal flag, and optional confirmed email.
- `cancel(&self, id: &str)` immediately interrupts a waiting finish.
- `grant(&self, id: &str) -> Option<MicrosoftSession>` obtains a clone of the same serialized session for test and connect. `release(&self, id: &str)` drops the temporary grant after connection. Grants expire after 30 minutes idle.
- `resume(&self, refresh_token: String, personal: bool, email: Option<String>) -> MicrosoftSession` restores a saved session. Retain one session per connection. Session fields are `pub personal: bool` and `pub email: Option<String>`.
- `async MicrosoftSession::refresh_token(&self) -> String` for the initial keychain write. `async access_token(&self, resource: Resource, persist: impl FnMut(&str) -> Result<(), String>) -> Result<String, String>` serializes renewals for both resources, caches the access tokens, and calls the synchronous persistence callback for a rotation before releasing the access token. A failed write is retried on the next call. Use a no-op callback only for provisional unsaved sessions. Core guards grants, credential destinations, connection IDs, and keychain updates. `Resource::{Mail,Graph}`.

IMAP adapter helpers are standalone. `async verify_graph(token: &str) -> Result<(), String>` sends an invalid MIME probe. `async submit_graph(token: &str, outgoing: &serde_json::Value) -> Result<serde_json::Value, String>` accepts the prepared native OutgoingMessage (standard base64 MIME and envelope with to, bcc, from), returns {accepted,rejected}, and submits exactly once. Use a Graph-resource token only. Graph creates the Sent copy. Prefixes include submissionRejected, outgoingAuthentication, outgoingNetwork and submissionUncertain. A response lost after sending is uncertain and must never be replayed automatically.

`is_microsoft_mail_host(&str)`, `is_microsoft_personal_host(&str)`, `is_microsoft_smtp_disabled(&str)`, and `is_microsoft_imap_disabled(&str)` return bool. Only the explicit SMTP-disabled diagnostic allows switching to Graph. `smtp_host(personal: bool) -> &'static str` gives the account-specific SMTP endpoint. Public `GRAPH_MESSAGE_LIMIT: usize` is 2,900,000 bytes including the injected Bcc header.

## App registration

The default desktop flow uses inlark's existing application ID and registered loopback redirect. It requests Exchange and Graph consent together, then redeems the authorization code for the Exchange audience. [Authorization code flow](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow).

Optional device authorization requires public client flows to be enabled in the Entra registration. The initial request uses the Exchange resource's `.default` scope with `openid email offline_access`. For a new user, static consent covers the delegated permissions configured on the registration, including Exchange `IMAP.AccessAsUser.All` and `SMTP.Send` and Graph `Mail.Send`. Refresh requests then target the specific service being used. Existing grants or tenant policies can still deny Graph sending. [Device authorization](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-device-code) and [static consent](https://learn.microsoft.com/en-us/entra/identity-platform/scopes-oidc#the-default-scope).

The unit tests use a scripted HTTP transport and Tokio's paused clock. Run them with `cargo test -p inlark-microsoft`.
