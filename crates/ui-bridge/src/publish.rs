//! Native-only binding and the corresponding WebView save message.

use super::{Error, Library, error_json};
use omni_knowledge::publication::{CuratorSave, CuratorSaveError, CuratorSaveOutcome};
use serde_json::{Value, json};

/// A complete escaped Markdown payload and small identity envelope fit this bridge bound.
pub(super) const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Borrow the identity, authored base and full draft without rewriting any bytes.
struct SaveText<'a> {
    library: &'a str,
    page: &'a str,
    version: &'a str,
    body: &'a str,
}

/// Bind one exact trusted native Save action to the already selected library.
/// The shell must call this from its curator action. Decoded WebView messages cannot perform binding.
pub fn bind_curator(library: &mut Library, message: &str) -> Result<(), Error> {
    let approval = library
        .approval
        .get_mut()
        .map_err(|_| Error::Publish(CuratorSaveError::Busy))?;
    *approval = None;
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(Error::Publish(CuratorSaveError::BudgetExhausted));
    }
    let value: Value = serde_json::from_str(message).map_err(|_| Error::Invalid)?;
    let request = SaveText::parse(&value).ok_or(Error::Invalid)?;
    *approval = Some(
        CuratorSave::bind(
            &library.root,
            request.library,
            request.page,
            request.version,
            request.body,
        )
        .map_err(Error::Publish)?,
    );
    Ok(())
}

/// Consume only a matching native approval and send an observable result to the same bridge.
pub(super) fn save(library: &Library, value: &Value) -> String {
    let Some(request) = SaveText::parse(value) else {
        return error_json(&Error::Invalid, "");
    };
    let approved = (|| {
        let mut slot = library.approval.lock().ok()?;
        if slot
            .as_ref()?
            .matches(request.library, request.page, request.version, request.body)
        {
            slot.take()
        } else {
            None
        }
    })();
    let Some(approved) = approved else {
        return error_json(&Error::Publish(CuratorSaveError::OwnerRequired), "");
    };
    match approved.publish() {
        Ok(CuratorSaveOutcome::Saved {
            version,
            content_digest,
            changed,
            automatic_marks,
        }) => json!({
            "op": "saveText",
            "version": version.as_str(),
            "content_digest": content_digest,
            "changed": changed,
            "automatic_marks": automatic_marks,
        })
        .to_string(),
        Ok(CuratorSaveOutcome::Conflict { current_version }) => json!({
            "op": "error",
            "code": "conflict",
            "kind": "version-conflict",
            "currentVersion": current_version.as_str(),
            "draft": request.body,
        })
        .to_string(),
        Err(error) => error_json(&Error::Publish(error), ""),
    }
}

impl<'a> SaveText<'a> {
    /// Require the five save fields. The page's transport `id` is ignored and adds no permission.
    fn parse(value: &'a Value) -> Option<Self> {
        let fields = value.as_object()?;
        if fields.get("op")?.as_str()? != "saveText" {
            return None;
        }
        let mut keys: Vec<&str> = fields.keys().map(String::as_str).collect();
        keys.retain(|key| *key != "id");
        keys.sort_unstable();
        if keys != ["body", "expected_version", "library_id", "op", "page_id"] {
            return None;
        }
        if let Some(id) = fields.get("id") {
            id.as_str()?;
        }
        Some(Self {
            library: fields.get("library_id")?.as_str()?,
            page: fields.get("page_id")?.as_str()?,
            version: fields.get("expected_version")?.as_str()?,
            body: fields.get("body")?.as_str()?,
        })
    }
}
