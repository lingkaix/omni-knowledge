//! Lexical refresh for the reader.
//!
//! [`refresh_lexical`] runs the native refresh owner. Embeddings stay off.
//! A native budget refusal is an incomplete refresh, and the previous generation stays selected.

pub use crate::mcp_native::{LexicalRefresh, refresh_lexical};
