//! OMGCode desktop shell (Tauri 2).
//!
//! The Rust side is the only authority. Every webview renders untrusted text and
//! reaches Rust only through commands that are (1) gated by a per-window Tauri
//! capability and (2) checked again against the window policy in
//! [`policy`]. See ADR-0045, ADR-0046, and ADR-0059.
//!
//! The data root, and either the model endpoint with the environment token or a
//! provider profile (whose recorded endpoint and stored credential are used
//! instead), come from the process command line ([`launch`]) and nowhere else.
//! With neither, each turn uses the active connection chosen in the `settings`
//! window, or the default endpoint while none is chosen (ADR-0064).

pub mod commands;
pub mod dialogs;
pub mod error;
pub mod launch;
pub mod policy;
pub mod shutdown;
pub mod windows;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use omgcode_app::desktop::{DesktopConfig, DesktopService};
use omgcode_app::{
    ChatClients, ChatSettings, ConnectionSource, LocalConnection, TokenSource,
    resolve_local_connection,
};
use tauri::{Manager, RunEvent};

use crate::launch::{LaunchArgs, USAGE};
use crate::shutdown::ShutdownGate;

/// Exit code for a command line that was not understood.
const EXIT_USAGE: u8 = 2;

/// A context size that is valid for any model, used only to validate the endpoint.
const PROBE_CONTEXT_TOKENS: u64 = 8192;

/// Builds and runs the application.
///
/// Exit codes: `0` after a normal close, `2` for a command-line usage error,
/// `1` for any other startup failure (endpoint rejected, data root or index
/// unusable, a selected provider profile unusable (unknown, no recorded endpoint,
/// or an unreadable credential), runtime could
/// not start). Every failure happens before a window
/// opens and prints a fixed or provider message to stderr. In a release build
/// on Windows the process has no console, so stderr is visible only when it is
/// redirected.
#[must_use]
pub fn run() -> ExitCode {
    // First, so that nothing is loaded by name before the limit holds (ADR-0180).
    if let Err(error) = omgcode_platform::library_search::restrict_to_system_folder() {
        eprintln!("omgcode-desktop: could not limit the library search: {error}");
        return ExitCode::FAILURE;
    }
    let Ok(args) = launch::parse_args(std::env::args_os().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(EXIT_USAGE);
    };
    prepare_tree_limits();
    let service = match open_service(args) {
        Ok(service) => Arc::new(service),
        Err(message) => {
            eprintln!("omgcode-desktop: {message}");
            return ExitCode::FAILURE;
        }
    };
    run_app(service)
}

/// Prepare tree limits before this process starts any child (ADR-0153).
///
/// On Linux this moves the process into its delegated cgroup's
/// `omgcode-supervisor` leaf and enables the `memory` and `pids` controllers
/// for that cgroup's children. cgroup v2 refuses the second step while the
/// delegated cgroup holds any process, and every child inherits its parent's
/// cgroup when it starts. Run here, before Tauri starts the WebKit helper
/// processes, every later child starts in the leaf and leaves the delegated
/// cgroup free for run cgroups. Prepared on the first limited run instead,
/// the helpers stay behind and every Claude Code turn and command tool call
/// fails. On Windows this does nothing.
///
/// A failure is reported to stderr and the application still starts: chat
/// with other connections works without limits, and each limited run
/// prepares again and reports its own failure.
fn prepare_tree_limits() {
    if let Err(error) = omgcode_platform::process::check_tree_limits() {
        eprintln!("omgcode-desktop: runs with tree limits are unavailable: {error}");
    }
}

/// Names the GTK program after the application identifier (ADR-0163).
///
/// GTK sends the program name as the Wayland `xdg_toplevel` app_id and as the
/// X11 `WM_CLASS` instance. Desktop shells find a window's desktop entry, and
/// so its icon, by that name. Without this the name is the executable's,
/// `omgcode-desktop`, which matches no entry: KDE Plasma on Wayland showed a
/// generic icon in the task bar and title bar. The packaged entry is named
/// after the identifier (ADR-0151). Must run before Tauri initialises GTK,
/// which keeps a name that is already set. Windows takes a window's icon from
/// the executable and needs nothing here.
#[cfg(target_os = "linux")]
fn name_the_program(identifier: &str) {
    glib::set_prgname(Some(identifier));
}

/// Validates the endpoint and opens the one service for this process.
fn open_service(args: LaunchArgs) -> Result<DesktopService, String> {
    let (data_root, endpoint, token_source) = match (args.provider_profile, args.endpoint) {
        (None, Some(endpoint)) => {
            // Validate the endpoint the way a chat turn would, so a malformed
            // or non-loopback endpoint fails now, with the provider's message.
            check_endpoint(&endpoint, None)?;
            let data_root =
                omgcode_app::data_root(args.data_dir).map_err(|error| error.to_string())?;
            (data_root, endpoint, TokenSource::Environment)
        }
        (None, None) => {
            // No connection argument: each turn reads the active connection
            // chosen in settings, and uses the default while none is chosen.
            // An unusable selection is reported by the turn, not here, so the
            // settings window stays reachable to change it.
            check_endpoint(launch::DEFAULT_ENDPOINT, None)?;
            let data_root =
                omgcode_app::data_root(args.data_dir).map_err(|error| error.to_string())?;
            (
                data_root,
                launch::DEFAULT_ENDPOINT.to_owned(),
                TokenSource::Active,
            )
        }
        (Some(name), _) => {
            // A selected profile is the only source of the endpoint, and the
            // launch default in `args.endpoint` is not used (ADR-0048). The
            // profile is resolved once now, so an unknown profile, a profile
            // of another provider, a profile with no recorded endpoint, or an
            // unreadable credential stops the launch before a window opens.
            let data_root =
                omgcode_app::data_root(args.data_dir).map_err(|error| error.to_string())?;
            let connection =
                resolve_local_connection(&data_root, &ConnectionSource::Profile(name.clone()))
                    .map_err(|error| error.to_string())?;
            // The token is held only through the check, because a cloud
            // endpoint is refused without one, and then dropped; each turn
            // resolves it again. The endpoint is the one the profile recorded,
            // and it is validated like any other so a hand-edited journal
            // cannot slip past.
            check_connection(&connection)?;
            (data_root, connection.endpoint, TokenSource::Profile(name))
        }
    };
    DesktopService::open(DesktopConfig {
        data_root,
        endpoint,
        token_source,
        stream: args.stream,
        claude_code: omgcode_app::desktop::ClaudeCodeHost::for_operator(claude_code_relay()),
    })
    .map_err(|error| format!("{}: {}", error.code(), error.message()))
}

/// The `omgcode` executable in this executable's folder, which a Claude Code
/// turn runs as its MCP relay (ADR-0111), or `None` when there is none. Every
/// release archive ships both executables in one folder, so
/// `omgcode workspace claude-code-grant` run from it grants this folder.
fn claude_code_relay() -> Option<PathBuf> {
    let desktop = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()?;
    let relay = desktop.parent()?.join(if cfg!(windows) {
        "omgcode.exe"
    } else {
        "omgcode"
    });
    relay.is_file().then_some(relay)
}

/// Validate an endpoint the way a chat turn would. The clients are discarded;
/// no request is made. A token is passed only so a cloud endpoint, which core
/// refuses without one, validates; it is never stored or sent.
fn check_endpoint(endpoint: &str, token: Option<&str>) -> Result<(), String> {
    let probe = ChatSettings::new(endpoint, "endpoint-check", PROBE_CONTEXT_TOKENS);
    ChatClients::new(&probe, token)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Validate a resolved profile connection the way a chat turn would, with a
/// plan session's clients for a ChatGPT profile (ADR-0093). No request is
/// made and no token is read.
fn check_connection(connection: &LocalConnection) -> Result<(), String> {
    let probe = ChatSettings::new(&connection.endpoint, "endpoint-check", PROBE_CONTEXT_TOKENS);
    ChatClients::for_connection(&probe, connection)
        .map(drop)
        .map_err(|error| error.to_string())
}

fn run_app(service: Arc<DesktopService>) -> ExitCode {
    // Decided before any window loads, because the settings window's first
    // read creates the settings store (ADR-0152). A store that cannot be read
    // leaves the guide closed; the settings window reports the failure.
    let open_setup = match service.setup_finished() {
        Ok(finished) => !finished,
        Err(_) => {
            eprintln!("omgcode-desktop: could not tell whether setup is finished");
            false
        }
    };
    let context = tauri::generate_context!();
    #[cfg(target_os = "linux")]
    name_the_program(&context.config().identifier);
    let observed = Arc::clone(&service);
    let built = tauri::Builder::default()
        .manage(service)
        .manage(ShutdownGate::default())
        .setup(move |app| {
            windows::create_windows(app)?;
            if open_setup {
                windows::present_setup(app);
            }
            // A turn that starts waiting for an approval shows the approvals
            // window (ADR-0105). The service keeps this observer and the handle
            // reaches the service through managed state; that cycle ends when
            // `DesktopService::shutdown` drops the observer.
            let handle = app.handle().clone();
            if observed
                .set_approval_wait_observer(Arc::new(move || windows::present_approvals(&handle)))
                .is_err()
            {
                eprintln!("omgcode-desktop: the approvals window will not open on its own");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::sessions::session_tree,
            commands::sessions::session_search,
            commands::sessions::session_transcript,
            commands::sessions::session_archive,
            commands::sessions::session_restore,
            commands::sessions::session_interrupt,
            commands::sessions::workspace_list,
            commands::sessions::session_create,
            commands::sessions::session_setup,
            commands::chat::chat_defaults,
            commands::chat::chat_send,
            commands::chat::chat_status,
            commands::chat::chat_cancel,
            commands::chat::chat_subscribe,
            commands::approvals::approvals_summary,
            commands::approvals_show_window,
            commands::approvals::approvals_list,
            commands::approvals::approval_detail,
            commands::approvals::approval_decide,
            commands::settings_show_window,
            commands::settings_show_workspace,
            commands::chat::chat_preferences_save,
            commands::chat::session_skills,
            commands::chat::session_context,
            commands::sessions::workspace_entries,
            commands::git::workspace_git_status,
            commands::files::workspace_file_view,
            commands::files::workspace_file_handlers,
            commands::files::workspace_file_open_with,
            commands::files::workspace_file_diff,
            commands::chat::connection_status,
            commands::chat::connection_select,
            commands::chat::session_model_select,
            commands::chat::session_effort_select,
            commands::chat::chat_models,
            commands::chat::session_context_breakdown,
            commands::settings::settings_overview,
            commands::settings::settings_choose_root,
            commands::settings::settings_register_workspace,
            commands::settings::settings_set_permissions,
            commands::settings::settings_choose_package_cache,
            commands::settings::settings_clear_package_cache,
            commands::settings::settings_unregister_workspace,
            commands::settings::settings_select_connection,
            commands::settings::settings_add_connection,
            commands::settings::settings_remove_connection,
            commands::settings::settings_sign_in_chatgpt,
            commands::settings::settings_cancel_chatgpt_sign_in,
            commands::settings::settings_chatgpt_sign_in_address,
            commands::settings::settings_sign_out_chatgpt,
            commands::settings::settings_set_api_key,
            commands::settings::settings_clear_scope,
            commands::settings::settings_repair_data_folder,
            commands::settings::settings_save_chat_defaults,
            commands::settings::settings_set_workspace_instructions,
            commands::settings::settings_import_skill,
            commands::settings::settings_import_review_skill,
            commands::settings::settings_set_skill_state,
            commands::settings::settings_remove_skill,
            commands::settings::settings_update_skill,
            commands::sessions::session_processes,
            commands::settings::settings_add_toolchain_profile,
            commands::settings::settings_remove_toolchain_profile,
            commands::settings::settings_add_package_profile,
            commands::settings::settings_remove_package_profile,
            commands::settings::settings_grant_container_folder,
            commands::settings::settings_add_claude_code,
            commands::settings::settings_grant_claude_code,
            commands::settings::settings_revoke_claude_code,
            commands::terminal::terminal_open,
            commands::terminal::terminal_input,
            commands::terminal::terminal_resize,
            commands::terminal::terminal_ack,
            commands::terminal::terminal_close,
            commands::settings::settings_set_git_identity,
            commands::settings::settings_clear_git_identity,
            commands::settings::settings_finish_setup,
            commands::settings::settings_updates,
            commands::settings::settings_set_update_check,
            commands::settings::settings_check_for_updates,
            commands::updates::update_check,
            commands::updates::update_download,
            commands::updates::update_dismiss,
            commands::settings::settings_grant_git_worker_folder,
            commands::settings::settings_repair_access,
            commands::settings::settings_revoke_container_grant,
            commands::settings::settings_add_web_fetch_host,
            commands::settings::settings_remove_web_fetch_host,
            commands::settings::settings_add_granted_folder,
            commands::settings::settings_set_granted_folder_access,
            commands::settings::settings_remove_granted_folder,
            commands::sessions::session_web_audit,
            commands::settings::settings_discover_toolchains,
            commands::settings::settings_add_discovered_profiles,
            commands::settings::settings_assign_toolchain_profile,
            commands::settings::settings_unassign_toolchain_profile,
            commands::settings::settings_select_source_control_account,
            commands::settings::settings_deselect_source_control_account,
            commands::settings::settings_add_review_host,
            commands::settings::settings_set_review_host_token,
            commands::settings::settings_remove_review_host,
            commands::settings::settings_sign_in_github,
            commands::settings::settings_cancel_github_sign_in,
            commands::settings::settings_github_sign_in_code,
            commands::settings::settings_log_in_source_control,
            commands::settings::settings_log_in_source_control_again,
            commands::settings::settings_cancel_source_control_log_in,
            commands::reviews::review_skills,
            commands::reviews::review_start,
            commands::reviews::review_progress,
            commands::reviews::review_cancel,
            commands::reviews::review_info,
            commands::reviews::review_remove,
            commands::settings::settings_choose_worktree_root,
            commands::settings::settings_reset_worktree_root,
            commands::worktrees::worktree_offer,
            commands::worktrees::worktree_remove,
            commands::workspace_accounts::workspace_account_select,
            commands::memories::settings_memories,
            commands::memories::settings_memory_add,
            commands::memories::settings_memory_update,
            commands::memories::settings_memory_delete,
            commands::memories::settings_set_memory_switches,
            commands::memories::settings_memory_preview
        ])
        .build(context);
    match built {
        Ok(app) => {
            app.run(|handle, event| {
                // Any exit path that did not come from the bounded shutdown is
                // stopped, run through that shutdown once, and then allowed.
                if let RunEvent::ExitRequested { code, api, .. } = event
                    && !handle.state::<ShutdownGate>().is_done()
                {
                    api.prevent_exit();
                    shutdown::begin(handle, code.unwrap_or(0));
                }
            });
            ExitCode::SUCCESS
        }
        Err(_) => {
            eprintln!("omgcode-desktop: the application could not start");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A selected profile is checked at launch, before the service or any
    /// window exists, and the check creates nothing in the data root.
    #[test]
    fn a_selected_profile_with_no_settings_store_stops_the_launch() {
        let root = std::env::temp_dir().join(format!(
            "omgcode-desktop-launch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let failure = open_service(LaunchArgs {
            data_dir: Some(root.clone()),
            endpoint: None,
            provider_profile: Some("lms".to_owned()),
            stream: true,
        })
        .err()
        .expect("no settings store exists");
        assert!(
            failure.starts_with("credential: no settings store exists"),
            "{failure}"
        );
        assert!(!root.exists(), "the launch check created the data root");
    }

    /// Without a profile the endpoint is validated first, so a bad endpoint is
    /// the reported failure and no data root is touched.
    #[test]
    fn a_bad_endpoint_without_a_profile_is_refused() {
        let failure = open_service(LaunchArgs {
            data_dir: Some(std::env::temp_dir().join("omgcode-desktop-never-created")),
            endpoint: Some("http://example.com:1234/v1".to_owned()),
            provider_profile: None,
            stream: true,
        })
        .err()
        .expect("a non-loopback endpoint is refused");
        assert!(failure.starts_with("provider:"), "{failure}");
    }

    /// With a profile the launch endpoint is not used at all (ADR-0048): a bad
    /// value there is ignored and the profile decides, here by having no
    /// settings store.
    #[test]
    fn a_selected_profile_ignores_the_launch_endpoint() {
        let root = std::env::temp_dir().join("omgcode-desktop-never-created-2");
        let failure = open_service(LaunchArgs {
            data_dir: Some(root.clone()),
            endpoint: Some("http://example.com:1234/v1".to_owned()),
            provider_profile: Some("lms".to_owned()),
            stream: true,
        })
        .err()
        .expect("no settings store exists");
        assert!(
            failure.starts_with("credential: no settings store exists"),
            "{failure}"
        );
        assert!(!root.exists());
    }

    const CLOUD: &str = "https://ollama.com/v1";

    #[test]
    fn a_cloud_endpoint_is_accepted_with_a_token_and_refused_without_one() {
        // Given the Ollama Cloud endpoint a profile launch resolves.
        // When the check runs with the profile's token, then it passes.
        assert_eq!(check_endpoint(CLOUD, Some("test-token")), Ok(()));
        // When it runs without a token (the --endpoint and default branches),
        // then the cloud endpoint is still refused.
        assert!(check_endpoint(CLOUD, None).is_err());
    }

    #[test]
    fn a_loopback_endpoint_needs_no_token() {
        assert_eq!(check_endpoint("http://127.0.0.1:1234/v1", None), Ok(()));
    }

    /// KDE Plasma on Wayland showed no icon because the window's app_id, the
    /// GTK program name, was `omgcode-desktop` and matched no desktop entry
    /// (ADR-0163). The program must be named after the identifier, and the
    /// packaged entry, its icon, and the packaging scripts must use that name.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_program_is_named_after_the_packaged_desktop_entry() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        let identifier = config["identifier"].as_str().expect("an identifier");

        name_the_program(identifier);
        assert_eq!(glib::prgname().as_deref(), Some(identifier));

        let packaging =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/linux");
        let entry = std::fs::read_to_string(packaging.join(format!("{identifier}.desktop")))
            .expect("a desktop entry named after the identifier");
        assert!(
            entry
                .lines()
                .any(|line| line == format!("Icon={identifier}")),
            "the entry's icon is not named after the identifier"
        );
        let common = std::fs::read_to_string(packaging.join("common.sh")).expect("common.sh");
        assert!(
            common
                .lines()
                .any(|line| line == format!("readonly APP_ID={identifier}")),
            "the packaging scripts install the entry and icons under another name"
        );
    }
}
