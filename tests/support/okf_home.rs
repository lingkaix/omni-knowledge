//! Initialize the shared notebook with its portable identity before any History operation.
use knowledge_core::{
    admission::{Account, Configuration, Decision, Origin, Scheduling},
    backend::Budget,
    jobs::Reservation,
};
use knowledge_storage::{InitOutcome, Preflight, Seed, Store, WriteContext, WritePolicy};
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::OnceLock,
};

/// Native identity of the shared OKF 0.3 notebook.
pub const LIBRARY: &str = "018fd2fb-90e5-7000-8000-000000000321";

/// Allow writes only to the selected disposable library.
pub struct Policy;

impl WritePolicy for Policy {
    /// Match the native selection used to publish the completed operation.
    fn current(&self) -> Result<WriteContext, knowledge_storage::Error> {
        Ok(WriteContext {
            library_id: LIBRARY.into(),
            revision: 0,
            text_root: "pages".into(),
            writable: true,
            raw_original_writes: false,
            outside_scope: vec![],
        })
    }
}

/// Keep the account's volume probe independent of every notebook's shorter lifetime.
fn account() -> &'static Account {
    static ACCOUNT: OnceLock<(&Account, tempfile::TempDir)> = OnceLock::new();

    unsafe extern "C" {
        /// Register a callback for normal process exit, returning zero on success.
        fn atexit(callback: extern "C" fn()) -> std::ffi::c_int;
    }

    /// Static values have no destructor. Remove only the empty volume probe directory.
    extern "C" fn cleanup() {
        if let Some((_, directory)) = ACCOUNT.get() {
            let _ = fs::remove_dir(directory.path());
        }
    }

    let (account, _) = ACCOUNT.get_or_init(|| {
        let directory = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        // SAFETY: The callback has the C ABI, uses only static state and cannot unwind.
        assert_eq!(unsafe { atexit(cleanup) }, 0);
        let account = Account::start(
            File::open(directory.path()).unwrap(),
            Configuration {
                memory_bytes: Some(512 << 20),
                storage_bytes: None,
            },
            Scheduling {
                max_pending: 8,
                max_records: 8,
                max_descriptor_bytes: 64 << 10,
                per_mount: 1,
            },
        )
        .unwrap();
        (account, directory)
    });
    account
}

/// Hold the notebook's metadata reservation through one storage operation.
pub fn with_preflight(operation: impl FnOnce(&Preflight<'_>)) {
    let memory_bytes = 4 << 20;
    let Decision::Ready(mut holding) = account()
        .reserve(
            Reservation {
                memory_bytes,
                temporary_bytes: 0,
            },
            Origin::BeforeVerification,
        )
        .unwrap()
    else {
        panic!("notebook reservation unavailable")
    };
    let preflight = Preflight {
        holding: &holding,
        budget: Budget {
            max_files: 1,
            max_bytes: 1 << 20,
            max_millis: 60_000,
            max_memory_bytes: memory_bytes,
        },
    };
    operation(&preflight);
    holding.finish().unwrap();
}

/// Establish the marker and the first state together in a private journey directory.
pub fn initialize(root: &Path, exclusions: &[&str]) {
    fs::set_permissions(root, Permissions::from_mode(0o700)).unwrap();
    let home = root.join("library");
    fs::create_dir(&home).unwrap();
    let store = Store::open(&home, LIBRARY, "setup", Policy).unwrap();
    let mut marker = serde_json::json!({
        "version": 2, "name": "Shared notebook", "library_id": LIBRARY,
        "text_root": "pages", "mounts": [], "convention_version": "0.3",
        "exposure": {"mode":"off", "sensitive":false, "excluded_paths":[], "transports":[]}
    });
    if !exclusions.is_empty() {
        marker["index_exclude"] = serde_json::json!(exclusions);
    }
    let marker = serde_json::to_vec(&marker).unwrap();
    let seed = Seed {
        path: "omni-knowledge.json",
        bytes: &marker,
    };
    with_preflight(|preflight| {
        assert!(matches!(
            store.initialize("setup", &[seed], preflight).unwrap(),
            InitOutcome::Initialized { .. }
        ))
    });
    for directory in ["raw", "sources"] {
        fs::create_dir(home.join(directory)).unwrap();
    }
}
