// gpui free language server client: framing, process transport, document sync,
// position encoding, edits, snippets, completion helpers and the server registry
pub mod client;
pub mod completion;
pub mod edit;
pub mod framing;
pub mod position;
pub mod registry;
pub mod restart;
pub mod snippet;
pub mod sync;
pub mod uri;

pub use client::{Client, Incoming, Pending, RequestError, RpcError};
pub use lsp_types as types;
pub use position::Encoding;
