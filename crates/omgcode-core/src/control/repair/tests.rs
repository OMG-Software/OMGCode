//! Plans are tested on every platform with scripted access checks. Windows
//! tests apply one with real access-control entries on temporary folders.

use std::fs;

use super::*;
use crate::control::{Action, ClaudeCodeDeclaration, FolderAccess, ProfileDeclaration};

struct Scene {
    store: ControlStore,
    base: PathBuf,
    workspace: WorkspaceId,
    workspace_dir: PathBuf,
    _directory: tempfile::TempDir,
}

const READ: ContainerGrantAccess = ContainerGrantAccess::ReadExecute;
const WRITE: ContainerGrantAccess = ContainerGrantAccess::ReadWrite;

impl Scene {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let base = directory.path().to_path_buf();
        let root = base.join("projects");
        let workspace_dir = root.join("app");
        fs::create_dir_all(&workspace_dir).expect("workspace");
        let mut store = ControlStore::open(&base.join("data")).expect("store");
        store.set_development_root(&root, 0).expect("root");
        let workspace = store
            .register_workspace(&workspace_dir, 1)
            .expect("registered")
            .id();
        Self {
            store,
            base,
            workspace,
            workspace_dir,
            _directory: directory,
        }
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.base.join(name);
        fs::create_dir_all(&path).expect("folder");
        path
    }

    /// A release folder with both programs; returns the worker's path.
    fn release(&self, name: &str) -> PathBuf {
        let folder = self.folder(name);
        let program = |name: &str| folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        for name in RELEASE_PROGRAMS {
            fs::write(program(name), b"program").expect("program");
        }
        program(RELEASE_PROGRAMS[0])
    }

    /// Assign a profile whose one root is the folder `name`.
    fn profile(&mut self, name: &str) -> PathBuf {
        let root = self.folder(name);
        self.store
            .add_profile(
                &ProfileDeclaration {
                    name: name.into(),
                    read_only_roots: vec![root.clone()],
                    ..ProfileDeclaration::default()
                },
                self.store.revision(),
            )
            .expect("profile");
        self.store
            .assign_profile(self.workspace, name, self.store.revision())
            .expect("assigned");
        root
    }

    /// A Claude Code connection with a program and a sign-in folder.
    fn connection(&mut self, name: &str) -> Uuid {
        let program = self
            .folder(&format!("{name}-tool"))
            .join(format!("claude{}", std::env::consts::EXE_SUFFIX));
        fs::write(&program, b"claude").expect("claude program");
        let config_folder = self.folder(&format!("{name}-sign-in"));
        self.store
            .add_claude_code_profile(
                &ClaudeCodeDeclaration {
                    name: name.into(),
                    program,
                    config_folder,
                },
                self.store.revision(),
            )
            .expect("connection")
            .id()
    }

    fn record(&mut self, path: &Path, access: ContainerGrantAccess) -> Uuid {
        self.store.test_record_grant(self.workspace, path, access)
    }

    /// Record `count` grants in the container: one on each folder in `first`,
    /// and the rest on new ones. Returns every granted folder.
    fn fill_container(&mut self, count: usize, first: &[&Path]) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = first.iter().map(|path| path.to_path_buf()).collect();
        while folders.len() < count {
            folders.push(self.folder(&format!("folder-{}", folders.len())));
        }
        for folder in &folders {
            self.record(folder, READ);
        }
        folders
    }

    /// A plan on a system where each path in `readable` has the entry its
    /// grant recorded and every list can be changed.
    fn plan(&self, program: &Path, readable: &[(&Path, ContainerAccess)]) -> AccessRepairPlan {
        self.plan_where(program, readable, true)
    }

    fn plan_where(
        &self,
        program: &Path,
        readable: &[(&Path, ContainerAccess)],
        revocable: bool,
    ) -> AccessRepairPlan {
        let readable: Vec<(PathBuf, ContainerAccess)> = readable
            .iter()
            .map(|(path, access)| (fs::canonicalize(path).expect("path"), *access))
            .collect();
        self.store.plan_repair_with(
            Some(program),
            &Checks {
                granted: &|_, path| {
                    let path = fs::canonicalize(path)?;
                    Ok(readable
                        .iter()
                        .find(|(entry, _)| *entry == path)
                        .map(|(_, access)| *access))
                },
                connection_granted: &|grant, _| Ok(Some(grant.role().access().into())),
                can_change: &|_| Ok(true),
                revocable: &|_| revocable,
            },
        )
    }
}

fn all_readable(paths: &[PathBuf]) -> Vec<(&Path, ContainerAccess)> {
    paths
        .iter()
        .map(|path| (path.as_path(), ContainerAccess::ReadWrite))
        .collect()
}

/// The folder name and access of each planned grant, in order.
fn granted(plan: &AccessRepairPlan) -> Vec<(String, ContainerGrantAccess)> {
    plan.to_grant()
        .iter()
        .map(|step| (leaf(&step.display()), step.access()))
        .collect()
}

fn revoked(plan: &AccessRepairPlan) -> Vec<String> {
    plan.to_revoke()
        .iter()
        .map(|step| leaf(step.display()))
        .collect()
}

fn leaf(display: &str) -> String {
    display
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn a_workspace_without_grants_gets_each_one_it_needs() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    scene.profile("rust");
    let shared = scene.folder("shared");
    scene
        .store
        .add_granted_folder(
            scene.workspace,
            &shared,
            Some("shared"),
            FolderAccess::new(true, false, true),
            scene.store.revision(),
        )
        .map(|_| ())
        .or_else(|error| {
            // Windows applies a real grant here, which the plan then finds.
            if CONTAINER_GRANTS_SUPPORTED {
                Ok(())
            } else {
                Err(error)
            }
        })
        .expect("granted folder");
    if CONTAINER_GRANTS_SUPPORTED {
        return;
    }
    let plan = scene.plan(&program, &[]);
    assert_eq!(
        granted(&plan),
        [
            ("app".into(), WRITE),
            ("shared".into(), READ),
            ("release".into(), READ),
            ("rust".into(), READ),
        ]
    );
    assert!(plan.to_revoke().is_empty());
    assert!(plan.skipped().is_empty(), "{:?}", plan.skipped());
}

/// The case that asked for this: OMGCode now runs from a new folder. The
/// earlier release's grant goes, the new folder's comes, and everything that
/// is in order stays.
#[test]
fn a_new_release_folder_replaces_the_earlier_one() {
    let mut scene = Scene::new();
    let app = scene.workspace_dir.clone();
    let earlier = scene.release("omgcode-1");
    let earlier = earlier.parent().expect("folder").to_path_buf();
    let program = scene.release("omgcode-2");
    let rust = scene.profile("rust");
    let manual = scene.folder("manual");
    scene.record(&app, WRITE);
    scene.record(&earlier, READ);
    scene.record(&rust, READ);
    scene.record(&manual, READ);
    let readable = [
        (app.as_path(), ContainerAccess::ReadWrite),
        (earlier.as_path(), ContainerAccess::ReadExecute),
        (rust.as_path(), ContainerAccess::ReadExecute),
        (manual.as_path(), ContainerAccess::ReadExecute),
    ];

    let plan = scene.plan(&program, &readable);

    assert_eq!(revoked(&plan), ["omgcode-1"]);
    assert_eq!(granted(&plan), [("omgcode-2".into(), READ)]);

    // Once that grant exists, nothing is left to do.
    let current = program.parent().expect("folder").to_path_buf();
    let stale = plan.revoke[0].grant_id;
    scene.store.test_record_revocation(stale);
    scene.record(&current, READ);
    let mut readable = readable.to_vec();
    readable.push((current.as_path(), ContainerAccess::ReadExecute));
    assert!(scene.plan(&program, &readable).is_empty());
}

/// A deleted release's grant is revoked when the folder is known to be gone,
/// and left, with its reason, when it cannot be found.
#[test]
fn a_grant_on_a_missing_folder_is_revoked_only_when_that_is_certain() {
    let mut scene = Scene::new();
    let app = scene.workspace_dir.clone();
    let program = scene.release("omgcode-2");
    let current = program.parent().expect("folder").to_path_buf();
    let gone = scene.folder("omgcode-1");
    scene.record(&app, WRITE);
    scene.record(&current, READ);
    scene.record(&gone, READ);
    fs::remove_dir(&gone).expect("delete");
    let readable = [
        (app.as_path(), ContainerAccess::ReadWrite),
        (current.as_path(), ContainerAccess::ReadExecute),
    ];

    let certain = scene.plan(&program, &readable);
    assert_eq!(revoked(&certain), ["omgcode-1"]);
    assert!(certain.to_grant().is_empty());

    let uncertain = scene.plan_where(&program, &readable, false);
    assert!(uncertain.is_empty());
    assert_eq!(uncertain.skipped().len(), 1);
    assert_eq!(uncertain.skipped()[0].reason, RepairSkip::GrantUnreachable);
}

/// A pending grant, an entry removed outside OMGCode, and a read-execute
/// grant on the workspace folder are each made again with the access needed.
#[test]
fn unsettled_lost_and_too_narrow_grants_are_made_again() {
    let mut scene = Scene::new();
    let app = scene.workspace_dir.clone();
    let program = scene.release("release");
    let release = program.parent().expect("folder").to_path_buf();
    let manual = scene.folder("manual");
    scene.record(&app, READ);
    scene
        .store
        .test_record_pending_grant(scene.workspace, &release, READ);
    scene.record(&manual, READ);

    let plan = scene.plan(
        &program,
        &[
            (app.as_path(), ContainerAccess::ReadExecute),
            (release.as_path(), ContainerAccess::ReadExecute),
        ],
    );

    assert_eq!(revoked(&plan), ["app", "release", "manual"]);
    assert_eq!(
        granted(&plan),
        [
            ("app".into(), WRITE),
            ("release".into(), READ),
            ("manual".into(), READ),
        ]
    );
}

/// An entry that cannot be read is not taken as in place: the grant is kept
/// and named.
#[test]
fn a_grant_whose_entry_cannot_be_read_is_kept_and_named() {
    let mut scene = Scene::new();
    let app = scene.workspace_dir.clone();
    scene.record(&app, WRITE);
    let program = scene.release("projects/app/release");
    let plan = scene.store.plan_repair_with(
        Some(&program),
        &Checks {
            granted: &|_, _| Err(io::Error::other("unread")),
            ..NO_ENTRIES
        },
    );
    assert!(plan.is_empty(), "{plan:?}");
    let [skipped] = plan.skipped() else {
        panic!("one folder is named: {plan:?}");
    };
    assert_eq!(leaf(&skipped.display), "app");
    assert_eq!(skipped.reason, RepairSkip::AccessUnknown);
}

/// The entry of a folder that was moved still reaches what lies beneath it,
/// and goes with its grant, so a release there is granted although it is
/// readable now. A folder readable in another way needs nothing.
#[test]
fn a_release_beneath_a_moved_granted_folder_is_granted() {
    let mut scene = Scene::new();
    let app = scene.workspace_dir.clone();
    let tools = scene.folder("tools");
    scene.record(&app, WRITE);
    scene.record(&tools, READ);
    fs::rename(&tools, scene.base.join("moved")).expect("move");
    let beneath = scene.release("moved/release");
    let elsewhere = scene.release("elsewhere");
    let readable = [
        (app.as_path(), ContainerAccess::ReadWrite),
        (
            beneath.parent().expect("folder"),
            ContainerAccess::ReadExecute,
        ),
        (
            elsewhere.parent().expect("folder"),
            ContainerAccess::ReadExecute,
        ),
    ];

    let plan = scene.plan(&beneath, &readable);
    assert_eq!(revoked(&plan), ["tools"]);
    assert_eq!(granted(&plan), [("release".into(), READ)]);

    let plan = scene.plan(&elsewhere, &readable);
    assert_eq!(revoked(&plan), ["tools"]);
    assert!(plan.to_grant().is_empty(), "{plan:?}");
}

/// Only a folder that nothing but its lost grant records is the operator's to
/// grant again when a repair stops.
#[test]
fn a_folder_only_the_operator_chose_is_marked() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    let rust = scene.profile("rust");
    let manual = scene.folder("manual");
    scene.record(&rust, READ);
    scene.record(&manual, READ);
    let plan = scene.plan(&program, &[]);
    let chosen: Vec<String> = plan
        .to_grant()
        .iter()
        .filter(|step| step.chosen())
        .map(|step| leaf(&step.display()))
        .collect();
    assert_eq!(chosen, ["manual"]);
}

/// Only a connection whose turns were observed ended is left to grant. One
/// whose turns may still run is a failure, also when it held no grant, as
/// after an earlier repair that ended the same way.
#[test]
fn a_connection_whose_turns_did_not_end_is_not_granted() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    let running = scene.connection("one");
    scene.connection("two");
    let mut outcome = AccessRepairOutcome {
        connections: scene.plan(&program, &[]).connections,
        ..AccessRepairOutcome::default()
    };
    let ready = outcome.ended_connections(|profile_id| {
        if profile_id == running {
            Err(ControlError::ClaudeCodeTurnsRunning)
        } else {
            Ok(())
        }
    });
    let names: Vec<&str> = ready.iter().map(PlannedConnection::name).collect();
    assert_eq!(names, ["two"]);
    assert!(outcome.connections.is_empty());
    assert!(
        matches!(
            outcome.failures.as_slice(),
            [RepairFailure { name, error: ControlError::ClaudeCodeTurnsRunning, .. }] if name == "one"
        ),
        "{:?}",
        outcome.failures
    );
}

/// The confirmed plan names the release folder by identity, so another folder
/// put at its path makes a different plan.
#[test]
fn a_replaced_release_folder_changes_a_connections_plan() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    scene.connection("claude");
    let confirmed = scene.plan(&program, &[]);
    assert_eq!(confirmed, scene.plan(&program, &[]));
    fs::rename(scene.base.join("release"), scene.base.join("aside")).expect("move");
    scene.release("release");
    let replaced = scene.plan(&program, &[]);
    assert_eq!(
        confirmed.connections()[0].read_folders(),
        replaced.connections()[0].read_folders()
    );
    assert_ne!(confirmed.connections(), replaced.connections());
}

/// A folder only an administrator can change, and one core's rules refuse,
/// are named and left.
#[test]
fn folders_that_cannot_be_granted_are_skipped() {
    let scene = Scene::new();
    let program = scene.release("projects/release");
    let plan = scene.store.plan_repair_with(
        Some(&program),
        &Checks {
            granted: &|_, _| Ok(None),
            connection_granted: &|_, _| Ok(None),
            can_change: &|_| Ok(false),
            revocable: &|_| true,
        },
    );
    assert!(plan.is_empty());
    let reasons: Vec<RepairSkip> = plan.skipped().iter().map(|skip| skip.reason).collect();
    assert_eq!(
        reasons,
        [
            RepairSkip::NeedsAdministrator,
            RepairSkip::Refused(
                "read grants under the development root must stay inside the workspace"
            ),
        ]
    );
}

/// A running release that cannot be opened is named, not taken as absent.
#[test]
fn a_release_folder_that_cannot_be_opened_is_named() {
    let scene = Scene::new();
    let program = scene.base.join("missing").join("omgcode");
    let plan = scene.plan(&program, &[]);
    assert_eq!(granted(&plan), [("app".into(), WRITE)]);
    assert_eq!(plan.skipped().len(), 1, "{:?}", plan.skipped());
    assert_eq!(plan.skipped()[0].reason, RepairSkip::ReleaseUnavailable);
    assert!(plan.skipped()[0].display.contains("missing"));
}

/// Without the program nothing on the release folder can be checked, so an
/// otherwise empty plan still says so.
#[test]
fn a_missing_program_is_named() {
    let mut scene = Scene::new();
    let app = scene.workspace_dir.clone();
    scene.record(&app, WRITE);
    scene.connection("claude");
    let plan = scene.store.plan_repair_with(
        None,
        &Checks {
            granted: &|_, _| Ok(Some(ContainerAccess::ReadWrite)),
            ..NO_ENTRIES
        },
    );
    assert!(plan.is_empty(), "{plan:?}");
    let [skipped] = plan.skipped() else {
        panic!("the program is named: {plan:?}");
    };
    assert!(skipped.display.starts_with("omgcode"));
    assert_eq!(skipped.reason, RepairSkip::ProgramMissing);
}

/// A run is refused without access to the workspace's package cache root, so
/// it is a need like a profile's root, not a folder only its grant records.
/// That holds also for a grant left `revoking`.
#[test]
fn a_package_cache_root_is_granted_and_not_marked_as_chosen() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    let cache = scene.folder("cache");
    scene
        .store
        .set_package_cache_root(scene.workspace, &cache, scene.store.revision())
        .expect("cache root");
    let cache_steps = |plan: &AccessRepairPlan| -> Vec<(ContainerGrantAccess, bool)> {
        plan.to_grant()
            .iter()
            .filter(|step| leaf(&step.display()) == "cache")
            .map(|step| (step.access(), step.chosen()))
            .collect()
    };
    let missing = scene.plan(&program, &[]);
    assert_eq!(cache_steps(&missing), [(READ, false)]);

    let grant = scene.record(&cache, READ);
    let lost = scene.plan(&program, &[]);
    assert_eq!(revoked(&lost), ["cache"]);
    assert_eq!(cache_steps(&lost), [(READ, false)]);

    scene
        .store
        .append(
            Action::ContainerRevokeRequested { grant_id: grant },
            scene.store.revision(),
        )
        .expect("revoking");
    let readable = [(cache.as_path(), ContainerAccess::ReadExecute)];
    let unsettled = scene.plan(&program, &readable);
    assert_eq!(revoked(&unsettled), ["cache"]);
    assert_eq!(cache_steps(&unsettled), [(READ, false)]);
}

/// Core refuses every grant while a connection's sign-in folder is not where
/// it was recorded. The plan finds that out before it revokes: an active grant
/// that could not be made again stays, and so does each other connection.
#[test]
fn nothing_is_revoked_that_a_moved_sign_in_folder_stops_being_granted() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    let manual = scene.folder("manual");
    scene.record(&manual, READ);
    scene.connection("one");
    let two = scene.connection("two");
    let earlier = scene.folder("earlier");
    scene.store.test_record_claude_code_grants(two, &earlier);
    let whole = scene.plan(&program, &[]);
    assert_eq!(revoked(&whole), ["manual"]);
    assert_eq!(whole.connections().len(), 2);

    fs::rename(
        scene.base.join("one-sign-in"),
        scene.base.join("one-elsewhere"),
    )
    .expect("move");
    let plan = scene.plan(&program, &[]);

    assert!(plan.is_empty(), "{plan:?}");
    for (name, sign_in) in [
        ("app", true),
        ("release", true),
        ("manual", true),
        ("two", true),
        ("one-sign-in", false),
    ] {
        let reason = plan
            .skipped()
            .iter()
            .find(|skipped| leaf(&skipped.display) == name)
            .map(|skipped| skipped.reason);
        if sign_in {
            assert!(
                matches!(reason, Some(RepairSkip::Refused(text)) if text.contains("sign-in folder changed")),
                "{name}: {reason:?}"
            );
        } else {
            assert_eq!(reason, Some(RepairSkip::FolderChanged));
        }
    }
}

/// An earlier release still in place keeps its grant when the running one's
/// folder cannot be granted instead.
#[test]
fn an_earlier_release_keeps_its_grant_when_the_new_one_cannot_be_granted() {
    let mut scene = Scene::new();
    let app = scene.workspace_dir.clone();
    let earlier = scene.release("omgcode-1");
    let earlier = earlier.parent().expect("folder").to_path_buf();
    let program = scene.release("omgcode-2");
    scene.record(&app, WRITE);
    scene.record(&earlier, READ);
    let plan = scene.store.plan_repair_with(
        Some(&program),
        &Checks {
            granted: &|_, path| {
                Ok((!path.ends_with("omgcode-2")).then_some(ContainerAccess::ReadWrite))
            },
            can_change: &|_| Ok(false),
            ..NO_ENTRIES
        },
    );
    assert!(plan.is_empty(), "{plan:?}");
    assert!(matches!(
        plan.skipped(),
        [skipped] if skipped.reason == RepairSkip::NeedsAdministrator
    ));
}

/// An unsettled grant refuses every run of its workspace, so it goes even when
/// no other can be made in its place.
#[test]
fn an_unsettled_grant_is_revoked_even_if_it_cannot_be_made_again() {
    let mut scene = Scene::new();
    let manual = scene.folder("manual");
    let program = scene.release("release");
    scene
        .store
        .test_record_pending_grant(scene.workspace, &manual, READ);
    let plan = scene.store.plan_repair_with(
        Some(&program),
        &Checks {
            can_change: &|_| Ok(false),
            ..NO_ENTRIES
        },
    );
    assert_eq!(revoked(&plan), ["manual"]);
    assert!(plan.to_grant().is_empty(), "{plan:?}");
    // It is named as lost, and not also as left alone.
    let [lost] = plan.unreplaced() else {
        panic!("one grant is lost: {plan:?}");
    };
    assert_eq!(leaf(&lost.display), "manual");
    assert_eq!(lost.reason, RepairSkip::NeedsAdministrator);
    assert!(lost.chosen);
    assert!(
        plan.skipped()
            .iter()
            .all(|skipped| leaf(&skipped.display) != "manual"),
        "{plan:?}"
    );
}

/// Nothing can be granted for a workspace that is not where it was recorded,
/// such as one on a drive that is not connected. Its active grants stay for
/// the repair that follows its return; an unsettled one goes and is named.
#[test]
fn a_moved_workspace_keeps_its_active_grants() {
    let mut scene = Scene::new();
    let earlier = scene.release("omgcode-1");
    let earlier = earlier.parent().expect("folder").to_path_buf();
    let program = scene.release("omgcode-2");
    let manual = scene.folder("manual");
    let unsettled = scene.folder("unsettled");
    let gone = scene.folder("gone");
    scene.record(&earlier, READ);
    scene.record(&manual, READ);
    scene.record(&gone, READ);
    scene
        .store
        .test_record_pending_grant(scene.workspace, &unsettled, READ);
    fs::remove_dir(&gone).expect("delete");
    let away = scene.base.join("away");
    fs::rename(&scene.workspace_dir, &away).expect("move");

    let plan = scene.plan(&program, &[]);
    let mut removed = revoked(&plan);
    removed.sort();
    assert_eq!(removed, ["gone", "unsettled"]);
    assert!(plan.to_grant().is_empty(), "{plan:?}");
    assert!(
        matches!(
            plan.unreplaced(),
            [lost] if leaf(&lost.display) == "unsettled"
                && lost.reason == RepairSkip::WorkspaceMoved
                && lost.chosen
        ),
        "{plan:?}"
    );
    for (name, reason) in [
        ("app", RepairSkip::FolderChanged),
        ("manual", RepairSkip::WorkspaceMoved),
        ("omgcode-2", RepairSkip::WorkspaceMoved),
    ] {
        assert!(
            plan.skipped()
                .iter()
                .any(|skipped| leaf(&skipped.display) == name && skipped.reason == reason),
            "{name}: {plan:?}"
        );
    }

    fs::rename(&away, &scene.workspace_dir).expect("move back");
    let back = granted(&scene.plan(&program, &[]));
    for name in ["app", "omgcode-2", "manual"] {
        assert!(back.iter().any(|(folder, _)| folder == name), "{back:?}");
    }
}

/// The limit on a container's grants is counted while planning, with the
/// grants that are revoked first left out.
#[test]
fn a_full_container_is_named_while_planning() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    let app = scene.workspace_dir.clone();
    scene.record(&app, WRITE);
    let mut readable = vec![app];
    let mut last = Uuid::nil();
    for index in 1..32 {
        let folder = scene.folder(&format!("folder-{index}"));
        last = scene.record(&folder, READ);
        readable.push(folder);
    }
    let readable: Vec<(&Path, ContainerAccess)> = readable
        .iter()
        .map(|path| (path.as_path(), ContainerAccess::ReadWrite))
        .collect();
    let plan = scene.plan(&program, &readable);
    assert!(plan.is_empty(), "{plan:?}");
    assert!(
        matches!(
            plan.skipped(),
            [SkippedRepair { reason: RepairSkip::Refused(text), .. }] if text.contains("at most 32")
        ),
        "{plan:?}"
    );

    scene.store.test_record_revocation(last);
    let plan = scene.plan(&program, &readable);
    assert_eq!(granted(&plan), [("release".into(), READ)]);
}

/// With one place left, a profile's root that holds the release folder takes
/// it: the one grant reaches both folders.
#[test]
fn a_covered_folder_takes_no_place_from_the_grant_that_covers_it() {
    let mut scene = Scene::new();
    let app = scene.workspace_dir.clone();
    scene.record(&app, WRITE);
    let mut readable = scene.fill_container(30, &[]);
    readable.push(app);
    scene.profile("tools");
    let program = scene.release("tools/release");
    let plan = scene.plan(&program, &all_readable(&readable));
    assert_eq!(granted(&plan), [("tools".into(), READ)]);
    assert!(plan.skipped().is_empty(), "{:?}", plan.skipped());

    // A root that cannot be granted covers nothing.
    let plan = scene.store.plan_repair_with(
        Some(&program),
        &Checks {
            granted: &|_, path| {
                Ok((!path.ends_with("tools") && !path.ends_with("release"))
                    .then_some(ContainerAccess::ReadWrite))
            },
            can_change: &|path| Ok(!path.ends_with("tools")),
            ..NO_ENTRIES
        },
    );
    assert_eq!(granted(&plan), [("release".into(), READ)]);
    assert!(matches!(
        plan.skipped(),
        [skipped] if skipped.reason == RepairSkip::NeedsAdministrator
    ));
}

/// An earlier release's grant that stays, because the running one's folder
/// cannot be granted, keeps its place, so no other grant is promised it.
#[test]
fn a_grant_that_stays_frees_no_place_for_another() {
    let mut scene = Scene::new();
    let earlier = scene.release("omgcode-1");
    let earlier = earlier.parent().expect("folder").to_path_buf();
    let program = scene.release("omgcode-2");
    scene.fill_container(32, &[&earlier]);
    let plan = |changeable: bool| {
        scene.store.plan_repair_with(
            Some(&program),
            &Checks {
                granted: &|_, path| {
                    Ok((!path.ends_with("omgcode-2") && !path.ends_with("app"))
                        .then_some(ContainerAccess::ReadWrite))
                },
                can_change: &|path| Ok(changeable || !path.ends_with("omgcode-2")),
                ..NO_ENTRIES
            },
        )
    };

    // The one place the earlier release frees goes to the workspace's folder,
    // so the running release has none and the earlier one stays after all.
    for changeable in [true, false] {
        let plan = plan(changeable);
        assert!(plan.is_empty(), "{plan:?}");
        for name in ["app", "omgcode-2"] {
            assert!(
                plan.skipped()
                    .iter()
                    .any(|skipped| leaf(&skipped.display) == name),
                "{name}: {plan:?}"
            );
        }
    }
}

/// One folder cannot hold two of a connection's roles, so a connection whose
/// program is in the release folder keeps its grants.
#[test]
fn a_connection_whose_program_is_in_the_release_folder_is_not_revoked() {
    let mut scene = Scene::new();
    let program = scene.release("claude-tool");
    let profile = scene.connection("claude");
    let earlier = scene.folder("earlier");
    scene
        .store
        .test_record_claude_code_grants(profile, &earlier);
    let plan = scene.plan(&program, &[]);
    assert!(plan.connections().is_empty(), "{plan:?}");
    assert!(
        plan.skipped().iter().any(|skipped| {
            skipped.display == "claude"
                && matches!(skipped.reason, RepairSkip::Refused(text) if text.contains("two roles"))
        }),
        "{plan:?}"
    );
}

/// A connection left out keeps its grants. One of them, on a folder that is
/// gone, refuses the other connection's sign-in folder, so that one is left
/// out as well, although it was checked first.
#[test]
fn a_connection_left_out_can_stop_another() {
    let mut scene = Scene::new();
    let elsewhere = scene.release("release");
    let one = scene.connection("one");
    let two = scene.connection("two");
    let gone = scene.folder("gone");
    for profile in [one, two] {
        scene.store.test_record_claude_code_grants(profile, &gone);
    }
    fs::remove_dir(&gone).expect("delete");
    assert_eq!(scene.plan(&elsewhere, &[]).connections().len(), 2);

    let beside_two = scene.release("two-tool");
    let plan = scene.plan(&beside_two, &[]);
    assert!(plan.connections().is_empty(), "{plan:?}");
    assert!(plan.to_revoke().is_empty(), "{plan:?}");
    for (name, text) in [("one", "changed"), ("two", "two roles")] {
        assert!(
            plan.skipped().iter().any(|skipped| {
                skipped.display == name
                    && matches!(skipped.reason, RepairSkip::Refused(reason) if reason.contains(text))
            }),
            "{name}: {plan:?}"
        );
    }
}

/// A connection is refused while a workspace's grant on a missing folder
/// stays, so it is planned only when that grant is revoked in the same repair:
/// not when the folder cannot be reached, or when the workspace waits for the
/// next plan.
#[test]
fn a_connection_waits_for_every_workspace_grant_on_a_missing_folder() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    let profile = scene.connection("claude");
    let earlier = scene.folder("earlier");
    scene
        .store
        .test_record_claude_code_grants(profile, &earlier);
    let gone = scene.folder("gone");
    scene.record(&gone, READ);
    fs::remove_dir(&gone).expect("delete");
    let kept = |plan: &AccessRepairPlan| {
        assert!(plan.connections().is_empty(), "{plan:?}");
        assert!(
            plan.skipped().iter().any(|skipped| {
                skipped.display == "claude"
                    && matches!(skipped.reason, RepairSkip::Refused(text) if text.contains("container grant's folder changed"))
            }),
            "{plan:?}"
        );
    };

    assert_eq!(scene.plan(&program, &[]).connections().len(), 1);
    kept(&scene.plan_where(&program, &[], false));

    // The grant on the missing folder belongs to a workspace of the next plan.
    for index in 0..MAX_REPAIR_STEPS {
        let path = scene.base.join("projects").join(format!("w{index}"));
        fs::create_dir(&path).expect("workspace");
        scene.workspace = scene
            .store
            .register_workspace(&path, scene.store.revision())
            .expect("registered")
            .id();
    }
    let gone = scene.folder("gone-too");
    scene.record(&gone, READ);
    fs::remove_dir(&gone).expect("delete");
    let bounded = scene.plan(&program, &[]);
    assert!(bounded.more());
    kept(&bounded);
}

/// Checks on a system where no container has any entry.
const NO_ENTRIES: Checks<'static> = Checks {
    granted: &|_, _| Ok(None),
    connection_granted: &|_, _| Ok(None),
    can_change: &|_| Ok(true),
    revocable: &|_| true,
};

/// A connection is left alone only while each role's grant is active and its
/// access-list entry is live. One that holds no grant, as after a grant that
/// failed once its revocation had succeeded, is planned again.
#[test]
fn a_connection_without_a_working_grant_for_each_role_is_planned() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    let profile = scene.connection("claude");
    let planned = |plan: &AccessRepairPlan| -> Vec<(String, bool)> {
        plan.connections()
            .iter()
            .map(|connection| (connection.name().to_owned(), connection.holds_grants()))
            .collect()
    };

    let empty = scene.plan(&program, &[]);
    assert_eq!(planned(&empty), [("claude".into(), false)]);
    let [tool, release] = empty.connections()[0].read_folders().map(leaf);
    assert_eq!(
        (tool.as_str(), release.as_str()),
        ("claude-tool", "release")
    );
    assert_eq!(
        leaf(empty.connections()[0].sign_in_folder()),
        "claude-sign-in"
    );

    let release = program.parent().expect("folder").to_path_buf();
    scene
        .store
        .test_record_claude_code_grants(profile, &release);
    assert!(scene.plan(&program, &[]).connections().is_empty());

    // An entry removed or narrowed outside OMGCode, for each role in turn.
    for lost in ClaudeCodeGrantRole::ALL {
        let live =
            |grant: &ClaudeCodeGrant| (grant.role() != lost).then(|| grant.role().access().into());
        let plan = scene.store.plan_repair_with(
            Some(&program),
            &Checks {
                connection_granted: &|grant, _| Ok(live(grant)),
                ..NO_ENTRIES
            },
        );
        assert_eq!(planned(&plan), [("claude".into(), true)], "{lost:?}");
    }
    let narrowed = scene.store.plan_repair_with(
        Some(&program),
        &Checks {
            connection_granted: &|_, _| Ok(Some(ContainerAccess::ReadExecute)),
            ..NO_ENTRIES
        },
    );
    assert_eq!(planned(&narrowed), [("claude".into(), true)]);
    let unread = scene.store.plan_repair_with(
        Some(&program),
        &Checks {
            connection_granted: &|_, _| Err(io::Error::other("unread")),
            ..NO_ENTRIES
        },
    );
    assert!(unread.connections().is_empty());
    assert_eq!(
        unread.skipped().len(),
        ClaudeCodeGrantRole::ALL.len(),
        "{:?}",
        unread.skipped()
    );
    assert!(
        unread
            .skipped()
            .iter()
            .all(|skipped| skipped.reason == RepairSkip::AccessUnknown)
    );
    // One entry that cannot be read keeps the connection's grants, whichever
    // other role lost its own.
    for unknown in ClaudeCodeGrantRole::ALL {
        for lost in ClaudeCodeGrantRole::ALL {
            if lost == unknown {
                continue;
            }
            let mixed = scene.store.plan_repair_with(
                Some(&program),
                &Checks {
                    connection_granted: &|grant, _| match grant.role() {
                        role if role == unknown => Err(io::Error::other("unread")),
                        role if role == lost => Ok(None),
                        role => Ok(Some(role.access().into())),
                    },
                    ..NO_ENTRIES
                },
            );
            assert!(mixed.connections().is_empty(), "{unknown:?} {lost:?}");
            assert!(
                matches!(
                    mixed.skipped(),
                    [skipped] if skipped.reason == RepairSkip::AccessUnknown
                ),
                "{unknown:?} {lost:?}: {:?}",
                mixed.skipped()
            );
        }
    }

    // The next release.
    let next = scene.release("next");
    assert_eq!(planned(&scene.plan(&next, &[])), [("claude".into(), true)]);
}

/// Two connections with grants on a deleted release are both repaired in one
/// go, a failed grant is planned again, and the next repair makes it.
#[cfg(windows)]
#[test]
fn connections_are_repaired_together_and_a_failed_one_is_retried() {
    let mut scene = Scene::new();
    let old = scene.release("omgcode-1");
    let old = old.parent().expect("folder").to_path_buf();
    for name in ["one", "two"] {
        scene.connection(name);
        scene
            .store
            .grant_claude_code(name, &old, scene.store.revision())
            .expect("the earlier grants");
    }
    let program = scene.release("omgcode-2");
    if crate::test_support::folders_found_by_identity(&old) {
        fs::remove_dir_all(&old).expect("delete the earlier release");
    }
    let plan = scene
        .store
        .plan_access_repair(Some(&program))
        .expect("plan");
    assert_eq!(plan.connections().len(), 2);
    let outcome = scene
        .store
        .repair_access(Some(&program), &plan, scene.store.revision())
        .expect("repaired");
    assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
    // Both are revoked, and neither is granted before its turns are waited for.
    assert_eq!(outcome.connections.len(), 2);
    assert!(scene.store.claude_code_grants().is_empty());
    let revision = scene.store.revision();
    assert!(matches!(
        scene
            .store
            .grant_repaired_connections(&outcome.connections, revision + 1),
        Err(ControlError::Conflict { .. })
    ));
    let failures = scene
        .store
        .grant_repaired_connections(&outcome.connections, revision)
        .expect("granted");
    assert!(failures.is_empty(), "{failures:?}");

    // Revoked, and never granted again, as when the grant was refused.
    scene
        .store
        .revoke_claude_code_grants("one")
        .expect("revoked");
    let plan = scene
        .store
        .plan_access_repair(Some(&program))
        .expect("plan again");
    assert_eq!(plan.connections().len(), 1, "{plan:?}");
    let outcome = scene
        .store
        .repair_access(Some(&program), &plan, scene.store.revision())
        .expect("retried");
    assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
    // Another folder at the confirmed path is refused.
    let release = program.parent().expect("folder").to_path_buf();
    let aside = release.with_file_name("aside");
    let revision = scene.store.revision();
    fs::rename(&release, &aside).expect("move the release");
    scene.release("omgcode-2");
    let failures = scene
        .store
        .grant_repaired_connections(&outcome.connections, revision)
        .expect("attempted");
    assert!(
        matches!(
            failures.as_slice(),
            [RepairFailure {
                error: ControlError::DirectoryChanged,
                ..
            }]
        ),
        "{failures:?}"
    );
    fs::remove_dir_all(&release).expect("remove the other folder");
    fs::rename(&aside, &release).expect("put the release back");
    let failures = scene
        .store
        .grant_repaired_connections(&outcome.connections, revision)
        .expect("granted");
    assert!(failures.is_empty(), "{failures:?}");
    let settled = scene
        .store
        .plan_access_repair(Some(&program))
        .expect("nothing left");
    assert!(settled.is_empty(), "{settled:?}");

    for name in ["one", "two"] {
        scene
            .store
            .revoke_claude_code_grants(name)
            .expect("cleaned up");
    }
    let ids: Vec<Uuid> = scene
        .store
        .container_grants()
        .iter()
        .map(|status| status.grant().id())
        .collect();
    assert!(scene.store.revoke_each(&ids).failures.is_empty());
}

/// One plan stays small enough for one confirmation and says when more
/// workspaces are left.
#[test]
fn a_plan_is_bounded_by_whole_workspaces() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    for index in 0..MAX_REPAIR_STEPS {
        let path = scene.base.join("projects").join(format!("w{index}"));
        fs::create_dir(&path).expect("workspace");
        let revision = scene.store.revision();
        scene
            .store
            .register_workspace(&path, revision)
            .expect("registered");
    }
    let plan = scene.plan(&program, &[]);
    assert_eq!(plan.to_grant().len(), MAX_REPAIR_STEPS);
    assert!(plan.more());
}

#[cfg(not(windows))]
#[test]
fn off_windows_nothing_is_planned() {
    let scene = Scene::new();
    let program = scene.release("release");
    let plan = scene
        .store
        .plan_access_repair(Some(&program))
        .expect("plan");
    assert_eq!(plan, AccessRepairPlan::default());
}

/// The whole repair on real folders: the grant on a deleted release is
/// recorded as revoked, the new release and the workspace are granted, a
/// changed plan is refused, and a second repair has nothing to do. On ReFS,
/// which cannot tell a deleted folder from a moved one, the old grant is left
/// alone and named.
#[cfg(windows)]
#[test]
fn a_repair_moves_the_grants_to_the_new_release() {
    let mut scene = Scene::new();
    let old = scene.release("omgcode-1");
    let old = old.parent().expect("folder").to_path_buf();
    scene
        .store
        .grant_container_access(scene.workspace, &old, READ, scene.store.revision())
        .expect("the earlier grant");
    fs::remove_dir_all(&old).expect("delete the earlier release");
    let program = scene.release("omgcode-2");
    let plan = scene
        .store
        .plan_access_repair(Some(&program))
        .expect("plan");
    assert_eq!(
        granted(&plan),
        [("app".into(), WRITE), ("omgcode-2".into(), READ)]
    );
    if !crate::test_support::folders_found_by_identity(program.parent().expect("folder")) {
        assert!(plan.to_revoke().is_empty(), "{plan:?}");
        assert!(matches!(
            plan.skipped(),
            [skipped] if skipped.reason == RepairSkip::GrantUnreachable
        ));
        return;
    }
    assert_eq!(revoked(&plan), ["omgcode-1"]);
    let refused = scene.store.repair_access(
        Some(&program),
        &AccessRepairPlan::default(),
        scene.store.revision(),
    );
    assert!(matches!(refused, Err(ControlError::GrantRefused(_))));

    let outcome = scene
        .store
        .repair_access(Some(&program), &plan, scene.store.revision())
        .expect("repaired");

    assert_eq!(outcome.granted, 2);
    assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
    assert!(outcome.revocations.failures.is_empty());
    assert!(crate::git_worker::worker_offerable(
        &scene.store,
        scene.workspace,
        Some(&program)
    ));
    let again = scene
        .store
        .plan_access_repair(Some(&program))
        .expect("plan again");
    assert!(again.is_empty(), "{again:?}");
    let ids: Vec<Uuid> = scene
        .store
        .container_grants()
        .iter()
        .map(|status| status.grant().id())
        .collect();
    assert!(scene.store.revoke_each(&ids).failures.is_empty());
}

/// A grant whose access-list change fails is revoked again, so the workspace
/// is not left with a pending grant that refuses its runs.
#[cfg(windows)]
#[test]
fn a_failed_grant_is_not_left_pending() {
    let mut scene = Scene::new();
    let program = scene.release("release");
    let plan = scene
        .store
        .plan_access_repair(Some(&program))
        .expect("plan");
    scene.store.fail_next_grant = true;
    let outcome = scene
        .store
        .repair_access(Some(&program), &plan, scene.store.revision())
        .expect("attempted");
    assert_eq!((outcome.granted, outcome.failures.len()), (1, 1));
    assert!(!scene.store.has_unsettled_grant(scene.workspace));
    let ids: Vec<Uuid> = scene
        .store
        .container_grants()
        .iter()
        .map(|status| status.grant().id())
        .collect();
    assert!(scene.store.revoke_each(&ids).failures.is_empty());
}
