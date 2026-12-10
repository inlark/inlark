# inlark JMAP provider

The Rust entry point is `inlark_jmap::call(account, credentials, method, params).await`. All arguments are borrowed. Inputs and successful results are serde_json values. Errors are displayable strings.

The account object contains `id`, `remoteId`, `connectionId`, and `config: {protocol:"jmap",serverUrl,username}`. Setup can omit remoteId. Optional name and senderName override account and identity labels. Credentials are `{"password":"…"}`. The user-configured HTTPS origin is the credential boundary. Explicit loopback URLs also accept HTTP. Session URLs, redirects and blob endpoints must share that origin. The caller retains credentials.

Methods follow the provider section of [the core contract](../mail-core/CONTRACT.md) and MailProvider in [the desktop model](../../packages/core/src/model.ts). Arguments below are positional arrays with the account already resolved by the core.

| Method                                           | Arguments                                    | Result                                  |
| ------------------------------------------------ | -------------------------------------------- | --------------------------------------- |
| testConnection, connect                          | []                                           | ConnectionTest or Account[]             |
| capabilities                                     | []                                           | ProviderCapabilities                    |
| mailboxes, identities                            | []                                           | Mailbox[] or Identity[]                 |
| query                                            | [query, position?, limit?]                   | ProviderPage with numeric next position |
| conversation, conversationMetadata               | [threadId] or [threadIds]                    | Message[]                               |
| messages                                         | [ids, bodies?]                               | Message[]                               |
| getStateToken                                    | []                                           | last observed Email state or null       |
| messagesWithState, conversationMetadataWithState | same as corresponding read                   | {messages,state} from the same read     |
| update                                           | [changes, destroy?, expectedState?]          | {updated,failures}                      |
| folder                                           | [operation,id?,name?,parentId?]              | null                                    |
| upload, download                                 | [base64,mediaType] or [attachment,maxBytes?] | blob ID or base64                       |
| rawMessage                                       | [messageId,maxBytes]                         | base64 RFC 5322 source                  |
| encryptionHints                                  | [email]                                      | [{message,headers}] with base64 headers |
| createDraft, prepareSubmission                   | [draft,messageId?,mimeBase64?]               | email ID or OutgoingMessage             |
| submit                                           | [outgoing,identityId]                        | {accepted,rejected,sentCopyPending?}    |
| submissionExists, fileSentCopy                   | [outgoing]                                   | boolean or "server"/"filed"             |
| close, dispose                                   | []                                           | null                                    |

The core owns local drafts, journals, undo, bulk action planning, unified pagination, polling and attachment staging. It passes a staged attachment's base64 data when no server blob is available. Protected composition requires precomposed MIME. A definite submission refusal has the prefix `submissionRejected:`. A lost or ambiguous response after submission requires reconciliation. A confirmed submission with an unconfirmed Sent-folder update returns sentCopyPending. The core can call fileSentCopy to repair the filing under an Email state guard after verifying submission. JMAP special-folder roles come from the server.
