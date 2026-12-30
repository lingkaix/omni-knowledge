//! Keep one selection and the original native checks through a delayed post.

use super::{Error, Library, project};
use omni_knowledge::{
    KnowledgeBase, mcp_native::NotebookAccess, native_service::scoped_read::WorkingAccess,
};
use serde_json::Value;
use std::{fs::File, os::unix::fs::MetadataExt, sync::Arc};

/// Checks retained by the actual contributors to one result, including mixed root listings.
#[derive(Default)]
pub(super) struct Dependencies {
    pub working: Option<WorkingAccess>,
    pub notebook: Option<NotebookAccess>,
}

/// One completed response that has not yet been admitted to the window.
pub struct Delivery {
    value: Value,
    access: Access,
}

/// Share the original pins while the window displays this response or its dependents.
#[derive(Clone)]
pub struct Access {
    selection: Arc<File>,
    dependencies: Arc<Dependencies>,
}

/// Return the identifier bound at selection. It cannot authorize another pick.
pub fn library_id(library: &Library) -> &str {
    &library.id
}

/// Resolve the actual marker at this root. Discovery of an ancestor is a refusal.
pub(super) fn selected(library: &Library) -> Result<KnowledgeBase, Error> {
    let kb = KnowledgeBase::open(&library.root).map_err(|_| Error::Invalid)?;
    let held = library.directory.metadata().map_err(|_| Error::Invalid)?;
    let current = library
        .root
        .symlink_metadata()
        .map_err(|_| Error::Invalid)?;
    if !current.is_dir()
        || (current.dev(), current.ino()) != (held.dev(), held.ino())
        || kb.root != library.root
        || kb.config.library_id.as_deref() != Some(library_id(library))
        || text_root(&kb)? != library.text_root
    {
        return Err(Error::Invalid);
    }
    Ok(kb)
}

/// Use the owner's serialized tree name, including its default for a missing declaration.
pub(super) fn text_root(kb: &KnowledgeBase) -> Result<String, Error> {
    match kb.config.text_root {
        None => Ok("wiki".into()),
        Some(root) => serde_json::to_value(root)
            .map_err(|_| Error::Invalid)?
            .as_str()
            .map(str::to_owned)
            .ok_or(Error::Invalid),
    }
}

/// Check the active selection even when the window displays no entries.
pub fn check_selection(library: &Library) -> Result<(), Error> {
    selected(library).map(drop)
}

/// Prepare only browse and read. No message field can supply native authority.
pub fn prepare(library: &Library, message: &str) -> Result<Delivery, Error> {
    if message.len() > super::MAX_MESSAGE_BYTES {
        return Err(Error::Invalid);
    }
    let request = serde_json::from_str(message).map_err(|_| Error::Invalid)?;
    prepare_value(library, &request)
}

/// Project one decoded request and bind its checks to the original pick.
pub(super) fn prepare_value(library: &Library, request: &Value) -> Result<Delivery, Error> {
    check_selection(library)?;
    let mut dependencies = Dependencies::default();
    let mut value = project(library, request, &mut dependencies)?;
    value["library_id"] = Value::String(library.id.clone());
    let access = Access {
        selection: library.directory.clone(),
        dependencies: Arc::new(dependencies),
    };
    Ok(Delivery { value, access })
}

/// Refuse a different selection or a withdrawn contribution without exposing the reply.
pub fn check_access(library: &Library, access: &Access) -> Result<(), Error> {
    if !Arc::ptr_eq(&library.directory, &access.selection) {
        return Err(Error::Invalid);
    }
    check_selection(library)?;
    if let Some(notebook) = &access.dependencies.notebook {
        notebook.check().map_err(|_| Error::NotLanded)?;
    }
    if let Some(working) = &access.dependencies.working {
        working
            .check(&access.selection, library_id(library))
            .map_err(|_| Error::NotFound)?;
    }
    Ok(())
}

/// Check at the final native boundary and call the host synchronously only on success.
/// The host stamps its current access number and posts inside the callback.
pub fn deliver(
    library: &Library,
    delivery: Delivery,
    post: impl FnOnce(Value),
) -> Result<Access, Error> {
    check_access(library, &delivery.access)?;
    post(delivery.value);
    Ok(delivery.access)
}
