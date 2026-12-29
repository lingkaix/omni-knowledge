//! Canonical annotations created by source import, using existing M1 and bootstrap owners.
use crate::{
    AssetMetadata, KnowledgeBase,
    native_service::{NativeLibraryService, NativeSource},
    storage,
};
use anyhow::{Context, Result, bail};
use knowledge_core::{
    admission::{Account, Decision, Holding, Origin},
    backend::Budget,
    jobs::Reservation,
};
use knowledge_storage::{ORIGINAL_BUDGET, Preflight};
use omni_service::{
    self as wire,
    authority::{LocalPolicy, NativeAuthority, TransportFacts},
};
use std::sync::Arc;

/// Reserve the existing account's complete synchronous inventory/copy scratch before effects.
fn holding(memory_bytes: u64, temporary_bytes: u64) -> Result<Holding> {
    match Account::current()?.reserve(
        Reservation {
            memory_bytes,
            temporary_bytes,
        },
        Origin::BeforeVerification,
    )? {
        Decision::Ready(value) => Ok(value),
        Decision::Waiting(reason) => bail!("import annotation is waiting: {reason:?}"),
    }
}

/// Select the imported file by its current admitted name, never by a path hash.
fn source(kb: &KnowledgeBase, path: &str, observed_bytes: u64) -> Result<NativeSource> {
    let allowance = observed_bytes.max(ORIGINAL_BUDGET.max_bytes);
    let (_, owner) = NativeAuthority::new();
    let (service, selection) = NativeLibraryService::ordinary_local_owned(
        kb.clone(),
        LocalPolicy {
            mode: wire::ExposureMode::ReadWrite,
            sensitive: false,
            excluded_paths: vec![],
            transports: vec![wire::Transport::OwnerStdio],
            http_hosts: vec![],
            http_origins: vec![],
        },
        &owner,
    )?;
    let session = service
        .connect_selected(&selection, TransportFacts::OwnerStdio)
        .map_err(|e| anyhow::anyhow!("import selection refused: {e:?}"))?;
    let command = wire::decode_request(&serde_json::to_vec(&serde_json::json!({
        "wire_version":1, "request_id":"import-annotations", "command":{
            "op":"refresh", "library_id":service.library_id(), "mount_ids":[],
            "verification":"full_hash", "embeddings":false, "operation_id":"import-annotations",
            "budget":{"max_files":ORIGINAL_BUDGET.max_files,"max_bytes":allowance.to_string(),"max_millis":ORIGINAL_BUDGET.max_millis,"max_memory_bytes":"536870912"}
        }
    }))?)?.command;
    let permit = service
        .native_scope(&session, &command, None)
        .map_err(|e| anyhow::anyhow!("import inventory refused: {e:?}"))?;
    let mut scratch = holding(ORIGINAL_BUDGET.max_memory_bytes, 16 * 1024 * 1024)?;
    let result = (|| {
        let context = holding(2 * 1024 * 1024, 0)?;
        service.reconcile_selection(
            &owner,
            permit.clone(),
            "pages",
            context,
            &Preflight {
                holding: &scratch,
                budget: ORIGINAL_BUDGET,
            },
            Some(path),
        )
    })();
    scratch.finish()?;
    let (inventory, _) = result?;
    let page = inventory.page(
        0,
        Budget {
            max_files: 1,
            max_memory_bytes: 2 * 1024 * 1024,
            ..ORIGINAL_BUDGET
        },
        holding(2 * 1024 * 1024 + 128 * 1024, 0)?,
    )?;
    anyhow::ensure!(
        page.complete() && page.issue().is_none() && !page.newer_available(),
        "import inventory changed"
    );
    let observed = page
        .observations()
        .find(|row| row.observation().stat.path.as_str() == path)
        .context("imported source absent from its receipt")?;
    let verify_bytes = observed.observation().stat.size_bytes.max(1);
    anyhow::ensure!(
        verify_bytes <= allowance,
        "native verification byte budget exhausted"
    );
    service.source_for_observed(
        &permit,
        observed,
        Budget {
            max_files: 1,
            max_bytes: verify_bytes,
            max_memory_bytes: 4 * 1024 * 1024,
            ..ORIGINAL_BUDGET
        },
    )
}

/// Create exactly one visible pointer for a newly copied original.
/// Existing annotations are collisions, never permission to replace an authored pointer or its body.
pub(crate) fn imported(
    kb: &KnowledgeBase,
    metadata: &AssetMetadata,
    observed_bytes: u64,
) -> Result<()> {
    anyhow::ensure!(
        kb.config.version == 2,
        "libraries created before 7852835 are pre-release format: re-run init and re-import; use a new empty library; inventory and preview remain available"
    );
    let source = Arc::new(source(kb, &metadata.path, observed_bytes)?);
    let pointer = format!("sources/{}.md", source.id().as_str());
    let size = metadata.tags.iter().try_fold(
        metadata.path.capacity() + metadata.description.capacity(),
        |n, tag| {
            n.checked_add(tag.capacity())
                .context("annotation quote overflow")
        },
    )?;
    let mut credit = holding(
        (size as u64)
            .checked_mul(64)
            .and_then(|n| n.checked_add(65536))
            .context("annotation quote overflow")?,
        0,
    )?;
    let result = (|| {
        source.check()?;
        let data = serde_json::json!({
            "title":std::path::Path::new(&metadata.path).file_name().and_then(|s|s.to_str()).unwrap_or(""),
            "description":metadata.description, "tags":metadata.tags
        });
        let text = format!("---\n{}---\n", serde_yaml::to_string(&data)?);
        storage::import_pointer(kb, &pointer, text.as_bytes(), source.clone())
    })();
    credit.finish()?;
    result
}
