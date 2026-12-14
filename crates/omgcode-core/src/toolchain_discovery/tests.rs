//! Detector tests on fixture trees laid out as Windows and Linux installs.
//! Detectors read the host's platform, not the build's, so both layouts run
//! on either CI host.

use super::*;
use crate::control::{
    MAX_PROFILE_PATH_ENTRIES, MAX_PROFILE_ROOTS, MAX_PROFILE_VARIABLES, MAX_VARIABLE_VALUE_BYTES,
    is_reserved_variable, valid_profile_name,
};
use tempfile::TempDir;

struct Tree {
    dir: TempDir,
}

impl Tree {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("fixture tree"),
        }
    }

    /// The fixture root. On Unix it is resolved, because discovery resolves
    /// programs found on `PATH`.
    fn base(&self) -> PathBuf {
        if cfg!(unix) {
            fs::canonicalize(self.dir.path()).expect("resolved fixture root")
        } else {
            self.dir.path().to_path_buf()
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        joined_path(&self.base(), relative)
    }

    fn dir(&self, relative: &str) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(&path).expect("fixture directory");
        path
    }

    fn file(&self, relative: &str) -> PathBuf {
        self.text(relative, "")
    }

    fn text(&self, relative: &str, contents: &str) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("fixture parent");
        fs::write(&path, contents).expect("fixture file");
        path
    }

    fn windows(&self) -> DiscoveryHost {
        self.dir("Windows/System32");
        DiscoveryHost::rooted_at(ProfilePlatform::Windows, &self.base())
    }

    fn linux(&self) -> DiscoveryHost {
        self.dir("usr/bin");
        DiscoveryHost::rooted_at(ProfilePlatform::Linux, &self.base())
    }

    /// An MSVC 14.50 toolset beside an older one, and a Windows SDK whose
    /// newest version lacks x64 `ucrt` libraries.
    fn msvc(&self) {
        for version in ["14.44.35207", "14.50.35717"] {
            self.file(&format!(
                "Program Files/Microsoft Visual Studio/18/Community/VC/Tools/MSVC/{version}/bin/Hostx64/x64/cl.exe"
            ));
        }
        let kits = "Program Files (x86)/Windows Kits/10";
        self.dir(&format!("{kits}/Lib/10.0.26100.0/um/x64"));
        self.dir(&format!("{kits}/Lib/10.0.26100.0/ucrt/x64"));
        self.dir(&format!("{kits}/Lib/10.0.99999.0/um/x64"));
        self.dir(&format!("{kits}/bin/10.0.26100.0/x64"));
    }

    fn tools(&self) -> PathBuf {
        self.path("Program Files/Microsoft Visual Studio/18/Community/VC/Tools/MSVC/14.50.35717")
    }

    fn kits(&self) -> PathBuf {
        self.path("Program Files (x86)/Windows Kits/10")
    }
}

fn named<'a>(proposals: &'a [ToolchainProposal], name: &str) -> &'a ToolchainProposal {
    proposals
        .iter()
        .find(|proposal| proposal.name() == name)
        .unwrap_or_else(|| panic!("no proposal {name}: {:?}", names(proposals)))
}

fn names(proposals: &[ToolchainProposal]) -> Vec<&str> {
    proposals.iter().map(ToolchainProposal::name).collect()
}

fn of_family(proposals: &[ToolchainProposal], family: ToolchainFamily) -> Vec<&str> {
    proposals
        .iter()
        .filter(|proposal| proposal.family() == family)
        .map(ToolchainProposal::name)
        .collect()
}

fn variable<'a>(proposal: &'a ToolchainProposal, name: &str) -> Option<&'a str> {
    proposal
        .environment()
        .iter()
        .find(|(variable, _)| variable == name)
        .map(|(_, value)| value.as_str())
}

fn variable_names(proposal: &ToolchainProposal) -> Vec<&str> {
    proposal
        .environment()
        .iter()
        .map(|(name, _)| name.as_str())
        .collect()
}

#[test]
fn windows_rust_uses_the_toolchain_directory_with_msvc_and_never_the_cargo_home() {
    let tree = Tree::new();
    let host = tree.windows();
    tree.msvc();
    let rustup = "Users/operator/.rustup";
    tree.text(
        &format!("{rustup}/settings.toml"),
        "version = \"12\"\ndefault_toolchain = \"stable-x86_64-pc-windows-msvc\"\n",
    );
    for toolchain in [
        "stable-x86_64-pc-windows-msvc",
        "1.99.1-x86_64-pc-windows-msvc",
    ] {
        tree.file(&format!("{rustup}/toolchains/{toolchain}/bin/rustc.exe"));
    }
    tree.dir(&format!("{rustup}/toolchains/incomplete/bin"));
    tree.file("Users/operator/.cargo/bin/cargo.exe");
    tree.text(
        "Users/operator/.cargo/credentials.toml",
        "token = \"secret\"",
    );

    let proposals = discover(&host.with_search_path(vec![tree.path("Users/operator/.cargo/bin")]));
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Rust),
        ["rust", "rust-1.99.1-x86_64-pc-windows-msvc"]
    );
    let rust = named(&proposals, "rust");
    let toolchain = tree.path(&format!(
        "{rustup}/toolchains/stable-x86_64-pc-windows-msvc"
    ));
    let system = tree.path("Windows/System32");
    assert_eq!(
        rust.read_only_roots(),
        [toolchain.clone(), tree.tools(), tree.kits(), system.clone()]
    );
    assert_eq!(
        rust.path_entries(),
        [
            toolchain.join("bin"),
            tree.tools().join("bin").join("Hostx64").join("x64"),
            tree.kits().join("bin").join("10.0.26100.0").join("x64"),
            system,
        ]
    );
    assert_eq!(variable_names(rust), ["INCLUDE", "LIB", "VCINSTALLDIR"]);
    assert!(rust.notes().contains(&ProposalNote::OfflineDependencies));
    assert!(!rust.notes().contains(&ProposalNote::NoMsvc));
    assert!(!rust.notes().contains(&ProposalNote::NotQualified));
    for proposal in &proposals {
        assert!(
            proposal
                .read_only_roots()
                .iter()
                .all(|root| !root.starts_with(tree.path("Users/operator/.cargo"))),
            "{proposal:?}"
        );
        assert!(
            proposal
                .environment()
                .iter()
                .all(|(name, _)| !name.starts_with("RUSTUP") && name != "CARGO_HOME")
        );
    }
}

#[test]
fn a_short_default_toolchain_name_selects_its_directory() {
    let tree = Tree::new();
    let host = tree.linux();
    let rustup = "home/operator/.rustup";
    tree.text(
        &format!("{rustup}/settings.toml"),
        "default_toolchain = \"stable\"\n",
    );
    for toolchain in [
        "1.99.1-x86_64-unknown-linux-gnu",
        "stable-x86_64-unknown-linux-gnu",
    ] {
        tree.file(&format!("{rustup}/toolchains/{toolchain}/bin/rustc"));
    }
    let proposals = discover(&host);
    let rust = named(&proposals, "rust");
    assert_eq!(rust.version(), Some("stable-x86_64-unknown-linux-gnu"));
    assert!(variable_names(rust).is_empty());
    named(&proposals, "rust-1.99.1-x86_64-unknown-linux-gnu");
}

#[test]
fn a_windows_msvc_rust_toolchain_without_msvc_says_linking_fails() {
    let tree = Tree::new();
    let host = tree.windows();
    tree.file("Users/operator/.rustup/toolchains/stable-x86_64-pc-windows-msvc/bin/rustc.exe");
    tree.file("Users/operator/.rustup/toolchains/stable-x86_64-pc-windows-gnu/bin/rustc.exe");
    let proposals = discover(&host);
    let msvc = proposals
        .iter()
        .find(|p| p.version() == Some("stable-x86_64-pc-windows-msvc"))
        .expect("msvc toolchain");
    assert!(msvc.notes().contains(&ProposalNote::NoMsvc));
    assert_eq!(msvc.read_only_roots().len(), 2);
    let gnu = proposals
        .iter()
        .find(|p| p.version() == Some("stable-x86_64-pc-windows-gnu"))
        .expect("gnu toolchain");
    assert!(!gnu.notes().contains(&ProposalNote::NoMsvc));
}

#[test]
fn msvc_uses_the_newest_toolset_and_the_newest_sdk_with_x64_libraries() {
    let tree = Tree::new();
    let host = tree.windows();
    tree.msvc();
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::CCpp), ["msvc"]);
    let msvc = named(&proposals, "msvc");
    assert_eq!(
        msvc.version(),
        Some("MSVC 14.50.35717, Windows SDK 10.0.26100.0")
    );
    let tools = tree.tools();
    let include = tree.kits().join("Include").join("10.0.26100.0");
    let lib = tree.kits().join("Lib").join("10.0.26100.0");
    let list = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|path| path.to_str().expect("UTF-8").to_owned())
            .collect::<Vec<_>>()
            .join(";")
    };
    assert_eq!(
        variable(msvc, "INCLUDE"),
        Some(
            list(&[
                tools.join("include"),
                include.join("ucrt"),
                include.join("um"),
                include.join("shared"),
            ])
            .as_str()
        )
    );
    assert_eq!(
        variable(msvc, "LIB"),
        Some(
            list(&[
                tools.join("lib").join("x64"),
                lib.join("ucrt").join("x64"),
                lib.join("um").join("x64"),
            ])
            .as_str()
        )
    );
    let vc = tree.path("Program Files/Microsoft Visual Studio/18/Community/VC");
    assert_eq!(
        variable(msvc, "VCINSTALLDIR"),
        Some(format!("{}\\", vc.to_str().expect("UTF-8")).as_str())
    );
    assert!(!msvc.notes().contains(&ProposalNote::NotQualified));
}

#[test]
fn windows_clang_and_mingw_gcc_are_proposed_and_marked_unqualified() {
    let tree = Tree::new();
    let host = tree.windows();
    tree.msvc();
    tree.file("Program Files/LLVM/bin/clang.exe");
    tree.dir("Program Files/LLVM/lib/clang/19");
    tree.file("msys64/ucrt64/bin/gcc.exe");
    tree.dir("msys64/ucrt64/lib/gcc/x86_64-w64-mingw32/14.2.0");
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::CCpp),
        ["msvc", "clang", "gcc"]
    );
    let clang = named(&proposals, "clang");
    assert_eq!(clang.version(), Some("19"));
    assert_eq!(
        clang.read_only_roots()[..3],
        [tree.path("Program Files/LLVM"), tree.tools(), tree.kits()]
    );
    assert!(clang.notes().contains(&ProposalNote::NotQualified));
    let gcc = named(&proposals, "gcc");
    assert_eq!(gcc.version(), Some("14.2.0"));
    assert_eq!(
        gcc.read_only_roots(),
        [tree.path("msys64/ucrt64"), tree.path("Windows/System32")]
    );
    assert!(gcc.notes().contains(&ProposalNote::NotQualified));
}

#[test]
fn java_homes_set_java_home_and_are_named_by_major_version() {
    let tree = Tree::new();
    let host = tree.windows();
    let jdk = tree.dir("Program Files/Eclipse Adoptium/jdk-21.0.2.13-hotspot");
    tree.file("Program Files/Eclipse Adoptium/jdk-21.0.2.13-hotspot/bin/java.exe");
    tree.file("Program Files/Eclipse Adoptium/jdk-21.0.2.13-hotspot/bin/javac.exe");
    tree.text(
        "Program Files/Eclipse Adoptium/jdk-21.0.2.13-hotspot/release",
        "IMPLEMENTOR=\"Eclipse Adoptium\"\nJAVA_VERSION=\"21.0.2\"\n",
    );
    tree.file("Program Files/Java/jre-17/bin/java.exe");
    tree.text(
        "Program Files/Java/jre-17/release",
        "JAVA_VERSION=\"17.0.1\"\n",
    );
    tree.dir("Program Files/Microsoft/Edge");
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Java),
        ["java", "java-17"]
    );
    let java = named(&proposals, "java");
    assert_eq!(java.version(), Some("21.0.2"));
    assert_eq!(variable(java, "JAVA_HOME"), jdk.to_str());
    assert_eq!(java.path_entries()[0], jdk.join("bin"));
    assert!(!java.notes().contains(&ProposalNote::JavaRuntimeOnly));
    assert!(
        named(&proposals, "java-17")
            .notes()
            .contains(&ProposalNote::JavaRuntimeOnly)
    );
}

#[test]
fn windows_python_needs_its_standard_library_and_skips_shims_aliases_and_venvs() {
    let tree = Tree::new();
    let local = "Users/operator/AppData/Local";
    let user = tree.dir(&format!("{local}/Programs/Python/Python313"));
    tree.file(&format!("{local}/Programs/Python/Python313/python.exe"));
    tree.file(&format!("{local}/Programs/Python/Python313/python313.dll"));
    tree.dir(&format!("{local}/Programs/Python/Python313/Lib"));
    tree.dir(&format!("{local}/Programs/Python/Python313/Scripts"));
    let system = tree.dir("Python314");
    tree.file("Python314/python.exe");
    tree.file("Python314/python314.dll");
    tree.dir("Python314/Lib");
    let shim = tree.dir(&format!("{local}/Python/bin"));
    tree.file(&format!("{local}/Python/bin/python.exe"));
    let alias = tree.dir(&format!("{local}/Microsoft/WindowsApps"));
    tree.file(&format!("{local}/Microsoft/WindowsApps/python.exe"));
    let venv = tree.dir("work/.venv/Scripts");
    tree.file("work/.venv/Scripts/python.exe");
    tree.file("work/.venv/pyvenv.cfg");
    let host = tree
        .windows()
        .with_search_path(vec![shim, alias, venv, system.clone()]);
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Python),
        ["python", "python-3.13"]
    );
    assert_eq!(named(&proposals, "python").read_only_roots()[0], system);
    let older = named(&proposals, "python-3.13");
    assert_eq!(older.version(), Some("3.13"));
    assert_eq!(
        older.path_entries(),
        [
            user.clone(),
            user.join("Scripts"),
            tree.path("Windows/System32")
        ]
    );
}

#[test]
fn strawberry_perl_lists_its_bins_and_git_perl_is_skipped() {
    let tree = Tree::new();
    tree.file("Strawberry/perl/bin/perl.exe");
    tree.dir("Strawberry/perl/site/bin");
    tree.dir("Strawberry/c/bin");
    let git = tree.dir("Program Files/Git/usr/bin");
    tree.file("Program Files/Git/usr/bin/perl.exe");
    let host = tree.windows().with_search_path(vec![git]);
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::Perl), ["perl"]);
    let perl = named(&proposals, "perl");
    assert_eq!(
        perl.read_only_roots(),
        [tree.path("Strawberry"), tree.path("Windows/System32")]
    );
    assert_eq!(
        perl.path_entries()[..3],
        [
            tree.path("Strawberry/perl/site/bin"),
            tree.path("Strawberry/perl/bin"),
            tree.path("Strawberry/c/bin"),
        ]
    );
    // Strawberry's MinGW is a C compiler too, but only through `PATH`.
    assert!(of_family(&proposals, ToolchainFamily::CCpp).is_empty());
}

#[test]
fn go_sets_its_root_and_never_switches_toolchains() {
    let tree = Tree::new();
    let host = tree.windows();
    let go = tree.dir("Program Files/Go");
    tree.file("Program Files/Go/bin/go.exe");
    tree.text(
        "Program Files/Go/VERSION",
        "go1.27.4\ntime 2026-10-01T00:00:00Z\n",
    );
    let proposals = discover(&host.with_goroot(go.clone()));
    assert_eq!(of_family(&proposals, ToolchainFamily::Go), ["go"]);
    let proposal = named(&proposals, "go");
    assert_eq!(proposal.version(), Some("1.27.4"));
    assert_eq!(variable(proposal, "GOROOT"), go.to_str());
    assert_eq!(variable(proposal, "GOTOOLCHAIN"), Some("local"));
    assert_eq!(variable(proposal, "GOENV"), Some("off"));
    assert_eq!(variable(proposal, "GOFLAGS"), Some("-buildvcs=false"));
}

#[test]
fn windows_node_preserves_symlinks_and_skips_shim_folders() {
    let tree = Tree::new();
    tree.file("Program Files/nodejs/node.exe");
    tree.dir("Program Files/nodejs/node_modules/npm");
    let nvm = "Users/operator/AppData/Roaming/nvm/v20.11.0";
    tree.file(&format!("{nvm}/node.exe"));
    tree.dir(&format!("{nvm}/node_modules"));
    let volta = tree.dir("Users/operator/AppData/Local/Volta/bin");
    tree.file("Users/operator/AppData/Local/Volta/bin/node.exe");
    let host = tree.windows().with_search_path(vec![volta]);
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Node),
        ["node", "node-2"]
    );
    for proposal in proposals
        .iter()
        .filter(|p| p.family() == ToolchainFamily::Node)
    {
        assert_eq!(
            variable(proposal, "NODE_OPTIONS"),
            Some("--preserve-symlinks --preserve-symlinks-main")
        );
        assert!(
            proposal
                .notes()
                .contains(&ProposalNote::NodeWindowsChildren)
        );
    }
    assert_eq!(named(&proposals, "node").version(), Some("20.11.0"));
}

#[test]
fn dotnet_reports_its_sdk_or_that_it_is_a_runtime() {
    let tree = Tree::new();
    let host = tree.windows();
    let machine = tree.dir("Program Files/dotnet");
    tree.file("Program Files/dotnet/dotnet.exe");
    tree.dir("Program Files/dotnet/shared/Microsoft.NETCore.App/9.0.1");
    tree.dir("Program Files/dotnet/sdk/9.0.100");
    tree.file("Users/operator/.dotnet/dotnet.exe");
    tree.dir("Users/operator/.dotnet/shared/Microsoft.NETCore.App/8.0.5");
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::DotNet),
        ["dotnet", "dotnet-8.0.5"]
    );
    let sdk = named(&proposals, "dotnet");
    assert_eq!(sdk.version(), Some("SDK 9.0.100"));
    assert_eq!(variable(sdk, "DOTNET_ROOT"), machine.to_str());
    assert_eq!(variable(sdk, "DOTNET_CLI_TELEMETRY_OPTOUT"), Some("1"));
    assert!(
        named(&proposals, "dotnet-8.0.5")
            .notes()
            .contains(&ProposalNote::DotnetRuntimeOnly)
    );
}

#[test]
fn windows_ruby_comes_from_rubyinstaller_folders() {
    let tree = Tree::new();
    let host = tree.windows();
    tree.file("Ruby33-x64/bin/ruby.exe");
    tree.dir("Ruby33-x64/lib/ruby/3.3.0");
    tree.dir("Ruby33-x64/lib/ruby/site_ruby");
    let proposals = discover(&host);
    let ruby = named(&proposals, "ruby");
    assert_eq!(ruby.version(), Some("3.3.0"));
    assert_eq!(ruby.path_entries()[0], tree.path("Ruby33-x64/bin"));
}

#[test]
fn linux_compilers_in_usr_share_the_system_roots() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.dir("lib/x86_64-linux-gnu");
    tree.file("usr/bin/gcc");
    tree.dir("usr/lib/gcc/x86_64-linux-gnu/13");
    tree.file("usr/bin/clang");
    tree.dir("usr/lib/llvm-18");
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::CCpp),
        ["gcc", "clang"]
    );
    let gcc = named(&proposals, "gcc");
    assert_eq!(gcc.version(), Some("13"));
    assert_eq!(gcc.read_only_roots(), [tree.path("usr"), tree.path("lib")]);
    assert_eq!(gcc.path_entries(), [tree.path("usr/bin")]);
    assert!(!gcc.notes().contains(&ProposalNote::NotQualified));
    let clang = named(&proposals, "clang");
    assert_eq!(clang.version(), Some("18"));
    assert!(clang.notes().contains(&ProposalNote::NotQualified));
}

#[cfg(unix)]
#[test]
fn linked_top_level_directories_and_jdk_aliases_are_not_listed_twice() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.dir("usr/lib64");
    std::os::unix::fs::symlink(tree.path("usr/lib64"), tree.path("lib64")).expect("link");
    let jdk = "usr/lib/jvm/java-21-openjdk-amd64";
    tree.file(&format!("{jdk}/bin/java"));
    tree.file(&format!("{jdk}/bin/javac"));
    std::os::unix::fs::symlink(tree.path(jdk), tree.path("usr/lib/jvm/default-java"))
        .expect("alias");
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::Java), ["java"]);
    let java = named(&proposals, "java");
    assert_eq!(java.read_only_roots(), [tree.path("usr")]);
    assert_eq!(
        java.path_entries(),
        [tree.path(&format!("{jdk}/bin")), tree.path("usr/bin")]
    );
    assert_eq!(variable(java, "JAVA_HOME"), tree.path(jdk).to_str());
}

#[cfg(unix)]
#[test]
fn a_path_program_resolves_to_its_installation() {
    let tree = Tree::new();
    let host = tree.linux();
    // Not a standard Go location: only the link on `PATH` leads here.
    let go = "srv/toolchains/go";
    tree.file(&format!("{go}/bin/go"));
    tree.text(&format!("{go}/VERSION"), "go1.22.2\n");
    std::os::unix::fs::symlink(tree.path(&format!("{go}/bin/go")), tree.path("usr/bin/go"))
        .expect("link");
    assert!(of_family(&discover(&host), ToolchainFamily::Go).is_empty());
    let proposals = discover(&host.with_search_path(vec![tree.path("usr/bin")]));
    assert_eq!(of_family(&proposals, ToolchainFamily::Go), ["go"]);
    let proposal = named(&proposals, "go");
    assert_eq!(variable(proposal, "GOROOT"), tree.path(go).to_str());
    assert_eq!(
        proposal.read_only_roots(),
        [tree.path(go), tree.path("usr")]
    );
}

#[cfg(unix)]
#[test]
fn a_bin_at_the_filesystem_root_is_never_proposed_as_a_root() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.file("bin/gcc");
    let proposals = discover(&host.with_search_path(vec![tree.path("bin")]));
    for proposal in &proposals {
        assert!(
            proposal
                .read_only_roots()
                .iter()
                .all(|root| *root != tree.base()),
            "{proposal:?}"
        );
    }
}

#[test]
fn a_windows_install_at_the_drive_root_is_never_proposed() {
    let tree = Tree::new();
    tree.file("python.exe");
    tree.dir("Lib");
    let host = tree.windows().with_search_path(vec![tree.base()]);
    assert!(of_family(&discover(&host), ToolchainFamily::Python).is_empty());
}

#[test]
fn linux_python_comes_from_usr_and_pyenv_and_skips_virtual_environments() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.file("usr/bin/python3");
    tree.dir("usr/lib/python3.12");
    tree.dir("usr/lib/python3");
    let pyenv = "home/operator/.pyenv/versions/3.13.1";
    tree.file(&format!("{pyenv}/bin/python3"));
    tree.dir(&format!("{pyenv}/lib/python3.13"));
    let venv = "work/.venv";
    tree.file(&format!("{venv}/bin/python3"));
    tree.dir(&format!("{venv}/lib/python3.12"));
    tree.file(&format!("{venv}/pyvenv.cfg"));
    let proposals = discover(&host.with_search_path(vec![tree.path(&format!("{venv}/bin"))]));
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Python),
        ["python", "python-3.12"]
    );
    assert_eq!(
        named(&proposals, "python").read_only_roots(),
        [tree.path(pyenv), tree.path("usr")]
    );
    assert_eq!(
        named(&proposals, "python-3.12").read_only_roots(),
        [tree.path("usr")]
    );
}

#[test]
fn a_distribution_node_also_reads_etc_ssl() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.file("usr/bin/node");
    tree.dir("etc/ssl/certs");
    let nvm = "home/operator/.nvm/versions/node/v22.1.0";
    tree.file(&format!("{nvm}/bin/node"));
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Node),
        ["node", "node-2"]
    );
    let nvm_node = named(&proposals, "node");
    assert_eq!(nvm_node.version(), Some("22.1.0"));
    assert_eq!(
        nvm_node.read_only_roots(),
        [tree.path(nvm), tree.path("usr")]
    );
    assert_eq!(
        named(&proposals, "node-2").read_only_roots(),
        [tree.path("usr"), tree.path("etc/ssl")]
    );
    assert!(nvm_node.environment().is_empty());
}

#[test]
fn linux_go_perl_ruby_and_dotnet_are_found_in_their_standard_places() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.file("usr/local/go/bin/go");
    tree.text("usr/local/go/VERSION", "go1.26.10\n");
    tree.file("usr/bin/perl");
    tree.dir("usr/share/perl/5.38.2");
    tree.file("usr/bin/ruby");
    tree.dir("usr/lib/ruby/3.2.0");
    tree.dir("usr/lib/ruby/vendor_ruby");
    tree.file("home/operator/.dotnet/dotnet");
    tree.dir("home/operator/.dotnet/shared/Microsoft.NETCore.App/8.0.5");
    tree.dir("home/operator/.dotnet/sdk/8.0.100");
    let proposals = discover(&host);
    assert_eq!(named(&proposals, "go").version(), Some("1.26.10"));
    assert_eq!(
        named(&proposals, "go").read_only_roots(),
        [tree.path("usr")]
    );
    assert_eq!(named(&proposals, "perl").version(), Some("5.38.2"));
    assert_eq!(named(&proposals, "ruby").version(), Some("3.2.0"));
    let dotnet = named(&proposals, "dotnet");
    assert_eq!(dotnet.version(), Some("SDK 8.0.100"));
    assert_eq!(
        dotnet.read_only_roots(),
        [tree.path("home/operator/.dotnet"), tree.path("usr")]
    );
}

#[test]
fn windows_git_roots_its_whole_install_and_puts_only_cmd_on_the_path() {
    let tree = Tree::new();
    let host = tree.windows();
    tree.file("Program Files/Git/cmd/git.exe");
    tree.file("Program Files/Git/mingw64/bin/git.exe");
    tree.text(
        "Program Files/Git/ReleaseNotes.html",
        "<h1>Git for Windows v2.52.0 Release Notes</h1>",
    );
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::Git), ["git"]);
    let git = named(&proposals, "git");
    assert_eq!(git.version(), Some("2.52.0"));
    assert_eq!(
        git.read_only_roots(),
        [
            tree.path("Program Files/Git"),
            tree.path("Windows/System32")
        ]
    );
    assert_eq!(git.path_entries()[0], tree.path("Program Files/Git/cmd"));
    assert_eq!(variable_names(git), ["GIT_TERMINAL_PROMPT"]);
    assert_eq!(variable(git, "GIT_TERMINAL_PROMPT"), Some("0"));
    // Git has not passed a confined acceptance run, and runs have no network.
    assert!(git.notes().contains(&ProposalNote::NotQualified));
    assert!(git.notes().contains(&ProposalNote::GitRemotes));
}

#[test]
fn windows_git_is_found_per_user_and_through_a_path_entry_at_any_depth() {
    let tree = Tree::new();
    tree.file("Users/operator/AppData/Local/Programs/Git/cmd/git.exe");
    // A portable Git that only `PATH` leads to, through its `mingw64\bin`.
    tree.file("Tools/PortableGit/cmd/git.exe");
    let portable = tree.dir("Tools/PortableGit/mingw64/bin");
    tree.file("Tools/PortableGit/mingw64/bin/git.exe");
    // A `git.exe` that belongs to no installation with a `cmd` launcher.
    let stray = tree.dir("Tools/Stray");
    tree.file("Tools/Stray/git.exe");
    let host = tree.windows().with_search_path(vec![portable, stray]);
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Git),
        ["git", "git-2"]
    );
    assert_eq!(
        named(&proposals, "git").read_only_roots()[0],
        tree.path("Users/operator/AppData/Local/Programs/Git")
    );
    let portable = named(&proposals, "git-2");
    assert_eq!(portable.version(), None);
    assert_eq!(
        portable.read_only_roots()[0],
        tree.path("Tools/PortableGit")
    );
    assert_eq!(
        portable.path_entries()[0],
        tree.path("Tools/PortableGit/cmd")
    );
}

#[test]
fn linux_git_roots_its_prefix() {
    let tree = Tree::new();
    tree.file("usr/bin/git");
    // Not a standard location, and nothing on `PATH` leads here.
    tree.file("opt/git/bin/git");
    let proposals = discover(&tree.linux());
    assert_eq!(of_family(&proposals, ToolchainFamily::Git), ["git"]);
    let git = named(&proposals, "git");
    assert_eq!(git.version(), None);
    assert_eq!(git.read_only_roots(), [tree.path("usr")]);
    assert_eq!(git.path_entries(), [tree.path("usr/bin")]);
    assert_eq!(variable(git, "GIT_TERMINAL_PROMPT"), Some("0"));
}

/// `PATH` entries are resolved with `canonicalize`, which gives a Windows host
/// verbatim paths, so this Linux layout runs on Unix hosts only.
#[cfg(unix)]
#[test]
fn a_linux_path_git_adds_its_own_prefix() {
    let tree = Tree::new();
    tree.file("usr/bin/git");
    tree.file("opt/git/bin/git");
    let host = tree
        .linux()
        .with_search_path(vec![tree.path("opt/git/bin")]);
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Git),
        ["git", "git-2"]
    );
    let other = named(&proposals, "git-2");
    assert_eq!(
        other.read_only_roots(),
        [tree.path("opt/git"), tree.path("usr")]
    );
    assert_eq!(other.path_entries()[0], tree.path("opt/git/bin"));
}

/// The folder holding `git` on `PATH` need not be called `bin`: the proposal
/// keeps that folder, so its `PATH` entry exists, and roots its parent.
#[cfg(unix)]
#[test]
fn a_linux_path_git_in_a_folder_not_called_bin_keeps_that_folder() {
    let tree = Tree::new();
    tree.file("opt/git/tools/git");
    let host = tree
        .linux()
        .with_search_path(vec![tree.path("opt/git/tools")]);
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::Git), ["git"]);
    let git = named(&proposals, "git");
    assert_eq!(
        git.read_only_roots(),
        [tree.path("opt/git"), tree.path("usr")]
    );
    assert_eq!(git.path_entries()[0], tree.path("opt/git/tools"));
    assert!(git.path_entries()[0].is_dir(), "a folder that exists");
    assert!(
        !git.path_entries().contains(&tree.path("opt/git/bin")),
        "no entry invented from the prefix"
    );
}

#[test]
fn a_git_without_a_launcher_or_a_bin_is_not_proposed() {
    let tree = Tree::new();
    let host = tree.windows();
    // Only `bin\git.exe`, no `cmd` launcher: not a layout this detector knows.
    tree.file("Program Files/Git/bin/git.exe");
    assert!(of_family(&discover(&host), ToolchainFamily::Git).is_empty());
    let other = Tree::new();
    let linux = other.linux();
    other.dir("usr/bin/git");
    assert!(of_family(&discover(&linux), ToolchainFamily::Git).is_empty());
}

#[test]
fn windows_gh_roots_only_its_folder_and_records_no_token() {
    let tree = Tree::new();
    let installed = tree.dir("Program Files/GitHub CLI");
    tree.file("Program Files/GitHub CLI/gh.exe");
    // The installer also puts its folder on `PATH`: one installation, one
    // proposal.
    let host = tree.windows().with_search_path(vec![installed]);
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::GithubCli), ["gh"]);
    let gh = named(&proposals, "gh");
    assert_eq!(gh.version(), None);
    assert_eq!(
        gh.read_only_roots(),
        [
            tree.path("Program Files/GitHub CLI"),
            tree.path("Windows/System32")
        ]
    );
    assert_eq!(
        gh.path_entries(),
        [
            tree.path("Program Files/GitHub CLI"),
            tree.path("Windows/System32")
        ]
    );
    assert_eq!(
        variable_names(gh),
        ["GH_PROMPT_DISABLED", "GH_NO_UPDATE_NOTIFIER"]
    );
    assert_eq!(variable(gh, "GH_PROMPT_DISABLED"), Some("1"));
    assert_eq!(variable(gh, "GH_NO_UPDATE_NOTIFIER"), Some("1"));
    // `gh` has not passed a confined acceptance run, runs have no network,
    // and the profile carries no GitHub sign-in.
    assert!(gh.notes().contains(&ProposalNote::NotQualified));
    assert!(gh.notes().contains(&ProposalNote::GithubOffline));
    assert!(
        gh.environment()
            .iter()
            .all(|(name, _)| !name.contains("TOKEN"))
    );
}

#[test]
fn windows_gh_is_found_through_path_and_a_shim_folder_is_skipped() {
    let tree = Tree::new();
    // A Scoop shim only starts a `gh.exe` elsewhere, which the profile would
    // not hold.
    let shims = tree.dir("Users/operator/scoop/shims");
    tree.file("Users/operator/scoop/shims/gh.exe");
    let tools = tree.dir("Tools/gh");
    tree.file("Tools/gh/gh.exe");
    let host = tree.windows().with_search_path(vec![shims, tools]);
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::GithubCli), ["gh"]);
    let gh = named(&proposals, "gh");
    assert_eq!(gh.read_only_roots()[0], tree.path("Tools/gh"));
    assert_eq!(gh.path_entries()[0], tree.path("Tools/gh"));
}

/// Windows paths ignore case, so a `PATH` entry for the installer's folder
/// typed in another case, with a trailing separator, is the same
/// installation. Only a Windows filesystem finds `gh.exe` through it.
#[cfg(windows)]
#[test]
fn a_windows_path_entry_in_another_case_is_the_same_gh() {
    let tree = Tree::new();
    let installed = tree.dir("Program Files/GitHub CLI");
    tree.file("Program Files/GitHub CLI/gh.exe");
    let typed = PathBuf::from(format!(
        "{}\\",
        installed.to_string_lossy().to_ascii_uppercase()
    ));
    let proposals = discover(&tree.windows().with_search_path(vec![typed]));
    assert_eq!(of_family(&proposals, ToolchainFamily::GithubCli), ["gh"]);
    assert_eq!(named(&proposals, "gh").read_only_roots()[0], installed);
}

/// A linked `gh.exe`, such as one in winget's `Links` folder, is rooted at
/// its target's folder, which the runner checks once it has resolved the
/// program. Detectors read the host's platform, so a Unix build runs this
/// with a Unix link; a Windows build needs the symbolic link privilege.
#[test]
fn a_windows_linked_gh_roots_its_target_folder() {
    let tree = Tree::new();
    let target = tree.file("Tools/gh/bin/gh.exe");
    let links = tree.dir("Tools/links");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&target, links.join("gh.exe"));
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&target, links.join("gh.exe"));
    if let Err(error) = linked {
        eprintln!("SKIPPED link assertions: this host cannot create a symlink: {error}");
        return;
    }
    let proposals = discover(&tree.windows().with_search_path(vec![links]));
    assert_eq!(of_family(&proposals, ToolchainFamily::GithubCli), ["gh"]);
    let gh = named(&proposals, "gh");
    let resolved = crate::run::native_form(
        fs::canonicalize(tree.path("Tools/gh/bin")).expect("resolved folder"),
    )
    .expect("drive-letter form");
    assert_eq!(gh.read_only_roots()[0], resolved);
    assert_eq!(gh.path_entries()[0], resolved);
}

/// Linux resolves a `gh` before rooting its folder, with `canonicalize`,
/// which gives a Windows host verbatim paths, so this runs on Unix hosts only.
#[cfg(unix)]
#[test]
fn linux_gh_in_usr_needs_only_the_system_roots() {
    let tree = Tree::new();
    tree.file("usr/bin/gh");
    let proposals = discover(&tree.linux());
    assert_eq!(of_family(&proposals, ToolchainFamily::GithubCli), ["gh"]);
    let gh = named(&proposals, "gh");
    assert_eq!(gh.read_only_roots(), [tree.path("usr")]);
    assert_eq!(gh.path_entries(), [tree.path("usr/bin")]);
    assert_eq!(variable(gh, "GH_PROMPT_DISABLED"), Some("1"));
}

/// `PATH` entries are resolved with `canonicalize`, which gives a Windows host
/// verbatim paths, so this Linux layout runs on Unix hosts only.
#[cfg(unix)]
#[test]
fn a_linux_path_gh_roots_only_its_own_folder_and_skips_shims() {
    let tree = Tree::new();
    tree.file("opt/gh/bin/gh");
    tree.file("home/operator/.asdf/shims/gh");
    let host = tree.linux().with_search_path(vec![
        tree.path("home/operator/.asdf/shims"),
        tree.path("opt/gh/bin"),
    ]);
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::GithubCli), ["gh"]);
    let gh = named(&proposals, "gh");
    // The folder that holds `gh`, not its parent: nothing else is needed.
    assert_eq!(
        gh.read_only_roots(),
        [tree.path("opt/gh/bin"), tree.path("usr")]
    );
    assert_eq!(gh.path_entries()[0], tree.path("opt/gh/bin"));
}

/// A `gh` found through `PATH` that links to a file of another name gives
/// no proposal, whether the folder is also a standard one or not: the
/// target's folder holds no `gh` for the profile's `PATH` to find.
#[cfg(unix)]
#[test]
fn a_path_gh_that_links_to_another_name_is_not_proposed() {
    let tree = Tree::new();
    tree.file("opt/gh/bin/gh-2.40");
    for folder in ["usr/local/bin", "home/operator/bin"] {
        tree.dir(folder);
        std::os::unix::fs::symlink(
            tree.path("opt/gh/bin/gh-2.40"),
            tree.path(&format!("{folder}/gh")),
        )
        .expect("link");
    }
    let host = tree.linux().with_search_path(vec![
        tree.path("usr/local/bin"),
        tree.path("home/operator/bin"),
    ]);
    assert!(of_family(&discover(&host), ToolchainFamily::GithubCli).is_empty());
}

/// The `shims` folder is checked as `PATH` names it, before its `gh` is
/// followed, so a shim that links to a real installation is still skipped.
#[cfg(unix)]
#[test]
fn a_linked_gh_in_a_path_shims_folder_is_skipped() {
    let tree = Tree::new();
    tree.file("home/operator/.asdf/installs/gh/2.40.0/bin/gh");
    tree.dir("home/operator/.asdf/shims");
    std::os::unix::fs::symlink(
        tree.path("home/operator/.asdf/installs/gh/2.40.0/bin/gh"),
        tree.path("home/operator/.asdf/shims/gh"),
    )
    .expect("link");
    let host = tree
        .linux()
        .with_search_path(vec![tree.path("home/operator/.asdf/shims")]);
    assert!(of_family(&discover(&host), ToolchainFamily::GithubCli).is_empty());
}

/// The runner resolves the program before it checks its folder against the
/// roots, so a linked `gh` in a standard folder is rooted at its target.
#[cfg(unix)]
#[test]
fn a_linked_gh_in_a_standard_folder_roots_its_target_folder() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.file("opt/gh/bin/gh");
    tree.dir("usr/local/bin");
    std::os::unix::fs::symlink(tree.path("opt/gh/bin/gh"), tree.path("usr/local/bin/gh"))
        .expect("link");
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::GithubCli), ["gh"]);
    let gh = named(&proposals, "gh");
    assert_eq!(
        gh.read_only_roots(),
        [tree.path("opt/gh/bin"), tree.path("usr")]
    );
    assert_eq!(gh.path_entries()[0], tree.path("opt/gh/bin"));
}

/// A link into a `shims` folder, or to a file of another name, leaves no
/// folder whose own `gh` the profile could start.
#[cfg(unix)]
#[test]
fn a_linked_gh_whose_target_is_a_shim_or_another_name_is_not_proposed() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.file("home/operator/.asdf/shims/gh");
    tree.file("opt/gh/bin/gh-2.40");
    tree.dir("usr/local/bin");
    std::os::unix::fs::symlink(
        tree.path("home/operator/.asdf/shims/gh"),
        tree.path("usr/bin/gh"),
    )
    .expect("link");
    std::os::unix::fs::symlink(
        tree.path("opt/gh/bin/gh-2.40"),
        tree.path("usr/local/bin/gh"),
    )
    .expect("link");
    assert!(of_family(&discover(&host), ToolchainFamily::GithubCli).is_empty());
}

#[test]
fn a_gh_that_is_not_a_file_is_not_proposed() {
    let tree = Tree::new();
    let host = tree.windows();
    tree.dir("Program Files/GitHub CLI/gh.exe");
    assert!(of_family(&discover(&host), ToolchainFamily::GithubCli).is_empty());
    let other = Tree::new();
    let linux = other.linux();
    other.dir("usr/bin/gh");
    assert!(of_family(&discover(&linux), ToolchainFamily::GithubCli).is_empty());
}

/// A host with every family installed, for the invariants below.
/// Fedora's `rust` package: `rustc` and `cargo` in `/usr/bin` and the
/// standard library in `/usr/lib/rustlib`, with no rustup home. `/usr` is
/// already in the system part, so the profile adds nothing to it.
#[cfg(unix)]
#[test]
fn a_distribution_rust_in_usr_needs_only_the_system_roots() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.file("usr/bin/rustc");
    tree.file("usr/bin/cargo");
    tree.dir("usr/lib/rustlib/x86_64-unknown-linux-gnu/lib");
    tree.dir("usr/lib64");
    std::os::unix::fs::symlink(tree.path("usr/lib64"), tree.path("lib64")).expect("link");
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::Rust), ["rust"]);
    let rust = named(&proposals, "rust");
    assert_eq!(rust.version(), None);
    assert_eq!(rust.read_only_roots(), [tree.path("usr")]);
    assert_eq!(rust.path_entries(), [tree.path("usr/bin")]);
    assert!(variable_names(rust).is_empty());
    assert_eq!(
        rust.notes(),
        [
            ProposalNote::OfflineDependencies,
            ProposalNote::NotQualified
        ]
    );
}

/// A `rustc` with no `lib/rustlib` beside its `bin` is not an installation:
/// rustup's proxies in `~/.cargo/bin` are regular files of that shape.
#[cfg(unix)]
#[test]
fn a_rustc_without_its_standard_library_is_not_proposed() {
    let tree = Tree::new();
    tree.file("usr/bin/rustc");
    tree.file("home/operator/.cargo/bin/rustc");
    tree.file("home/operator/.cargo/bin/rustup");
    let host = tree
        .linux()
        .with_search_path(vec![tree.path("home/operator/.cargo/bin")]);
    assert!(of_family(&discover(&host), ToolchainFamily::Rust).is_empty());
}

/// Arch's `rustup` package links `/usr/bin/rustc` to `rustup`. The link
/// leads to a file of another name, so even with a `lib/rustlib` present it
/// is not proposed.
#[cfg(unix)]
#[test]
fn a_rustc_that_links_to_rustup_is_not_proposed() {
    let tree = Tree::new();
    let host = tree.linux();
    tree.file("usr/bin/rustup");
    std::os::unix::fs::symlink(tree.path("usr/bin/rustup"), tree.path("usr/bin/rustc"))
        .expect("link");
    tree.dir("usr/lib/rustlib");
    let proposals = discover(&host.with_search_path(vec![tree.path("usr/bin")]));
    assert!(of_family(&proposals, ToolchainFamily::Rust).is_empty());
}

/// A rustup toolchain's own `bin` on `PATH` is left to the rustup detector,
/// so it is proposed once, as a qualified rustup toolchain.
#[cfg(unix)]
#[test]
fn a_rustup_toolchain_on_path_is_proposed_once_by_rustup() {
    let tree = Tree::new();
    let toolchain = "home/operator/.rustup/toolchains/stable-x86_64-unknown-linux-gnu";
    tree.file(&format!("{toolchain}/bin/rustc"));
    tree.dir(&format!("{toolchain}/lib/rustlib"));
    let host = tree
        .linux()
        .with_search_path(vec![tree.path(&format!("{toolchain}/bin"))]);
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::Rust), ["rust"]);
    let rust = named(&proposals, "rust");
    assert_eq!(rust.version(), Some("stable-x86_64-unknown-linux-gnu"));
    assert!(!rust.notes().contains(&ProposalNote::NotQualified));
}

/// A rustup home that is a link: the toolchain's `bin` on `PATH` resolves
/// under the link's target, and is still left to the rustup detector.
#[cfg(unix)]
#[test]
fn a_rustup_toolchain_under_a_linked_rustup_home_is_proposed_once() {
    let tree = Tree::new();
    let toolchain = "toolchains/stable-x86_64-unknown-linux-gnu";
    tree.file(&format!("srv/rustup/{toolchain}/bin/rustc"));
    tree.dir(&format!("srv/rustup/{toolchain}/lib/rustlib"));
    tree.dir("home/operator");
    std::os::unix::fs::symlink(tree.path("srv/rustup"), tree.path("home/operator/.rustup"))
        .expect("link");
    let host = tree.linux().with_search_path(vec![
        tree.path(&format!("home/operator/.rustup/{toolchain}/bin")),
    ]);
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::Rust), ["rust"]);
    let rust = named(&proposals, "rust");
    assert_eq!(rust.version(), Some("stable-x86_64-unknown-linux-gnu"));
    assert!(!rust.notes().contains(&ProposalNote::NotQualified));
}

/// A folder whose name only begins with the rustup home's name is beside
/// it, not inside it.
#[cfg(unix)]
#[test]
fn an_installation_beside_the_rustup_home_is_not_taken_for_rustups() {
    let tree = Tree::new();
    tree.dir("home/operator/.rustup/toolchains");
    tree.file("home/operator/.rustup-custom/bin/rustc");
    tree.dir("home/operator/.rustup-custom/lib/rustlib");
    let host = tree
        .linux()
        .with_search_path(vec![tree.path("home/operator/.rustup-custom/bin")]);
    let proposals = discover(&host);
    assert_eq!(of_family(&proposals, ToolchainFamily::Rust), ["rust"]);
    assert_eq!(
        named(&proposals, "rust").path_entries()[0],
        tree.path("home/operator/.rustup-custom/bin")
    );
}

/// Without a rustup default, an installation whose folder name holds a
/// higher number still follows every rustup toolchain, which keeps `rust`.
#[cfg(unix)]
#[test]
fn installed_rust_follows_every_rustup_toolchain_whatever_its_version() {
    let tree = Tree::new();
    tree.file("home/operator/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/rustc");
    tree.file("opt/rust-100/bin/rustc");
    tree.dir("opt/rust-100/lib/rustlib");
    let host = tree
        .linux()
        .with_search_path(vec![tree.path("opt/rust-100/bin")]);
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Rust),
        ["rust", "rust-rust-100"]
    );
    assert_eq!(
        named(&proposals, "rust").version(),
        Some("stable-x86_64-unknown-linux-gnu")
    );
    assert_eq!(named(&proposals, "rust-rust-100").version(), None);
}

/// The standalone installer's `/usr/local`, and a `PATH` link to an
/// installation elsewhere, which is rooted at the link's target, follow the
/// rustup default and are named by their installation folder.
#[cfg(unix)]
#[test]
fn installed_rust_beside_rustup_follows_its_default_and_roots_its_prefix() {
    let tree = Tree::new();
    let rustup = "home/operator/.rustup";
    tree.text(
        &format!("{rustup}/settings.toml"),
        "default_toolchain = \"stable-x86_64-unknown-linux-gnu\"\n",
    );
    tree.file(&format!(
        "{rustup}/toolchains/stable-x86_64-unknown-linux-gnu/bin/rustc"
    ));
    tree.file("usr/local/bin/rustc");
    tree.dir("usr/local/lib/rustlib");
    tree.file("opt/toolchains/bin/rustc");
    tree.dir("opt/toolchains/lib/rustlib");
    tree.dir("home/operator/bin");
    std::os::unix::fs::symlink(
        tree.path("opt/toolchains/bin/rustc"),
        tree.path("home/operator/bin/rustc"),
    )
    .expect("link");
    let host = tree
        .linux()
        .with_search_path(vec![tree.path("home/operator/bin")]);
    let proposals = discover(&host);
    assert_eq!(
        of_family(&proposals, ToolchainFamily::Rust),
        ["rust", "rust-local", "rust-toolchains"]
    );
    let local = named(&proposals, "rust-local");
    assert_eq!(local.read_only_roots(), [tree.path("usr")]);
    assert_eq!(
        local.path_entries(),
        [tree.path("usr/local/bin"), tree.path("usr/bin")]
    );
    assert!(local.notes().contains(&ProposalNote::NotQualified));
    let linked = named(&proposals, "rust-toolchains");
    assert_eq!(
        linked.read_only_roots(),
        [tree.path("opt/toolchains"), tree.path("usr")]
    );
    assert_eq!(linked.path_entries()[0], tree.path("opt/toolchains/bin"));
}

fn everything() -> (Tree, Vec<ToolchainProposal>) {
    let tree = Tree::new();
    let host = tree.windows();
    tree.msvc();
    tree.file("Users/operator/.rustup/toolchains/stable-x86_64-pc-windows-msvc/bin/rustc.exe");
    tree.file("Program Files/LLVM/bin/clang.exe");
    tree.file("Program Files/Java/jdk-21/bin/java.exe");
    tree.file("Python314/python.exe");
    tree.dir("Python314/Lib");
    tree.file("Strawberry/perl/bin/perl.exe");
    tree.file("Program Files/Go/bin/go.exe");
    tree.file("Program Files/Go/VERSION");
    tree.file("Program Files/nodejs/node.exe");
    tree.dir("Program Files/nodejs/node_modules");
    tree.file("Program Files/dotnet/dotnet.exe");
    tree.dir("Program Files/dotnet/shared");
    tree.file("Ruby33-x64/bin/ruby.exe");
    tree.dir("Ruby33-x64/lib/ruby");
    tree.file("Program Files/Git/cmd/git.exe");
    tree.file("Program Files/GitHub CLI/gh.exe");
    let proposals = discover(&host);
    (tree, proposals)
}

#[test]
fn every_family_has_a_detector_and_a_proposal_on_a_full_host() {
    let (_tree, proposals) = everything();
    for family in [
        ToolchainFamily::Rust,
        ToolchainFamily::CCpp,
        ToolchainFamily::Java,
        ToolchainFamily::Python,
        ToolchainFamily::Perl,
        ToolchainFamily::Go,
        ToolchainFamily::Node,
        ToolchainFamily::DotNet,
        ToolchainFamily::Ruby,
        ToolchainFamily::Git,
        ToolchainFamily::GithubCli,
    ] {
        assert!(
            !of_family(&proposals, family).is_empty(),
            "{family:?}: {:?}",
            names(&proposals)
        );
    }
    assert_eq!(
        names(&proposals),
        [
            "rust", "msvc", "clang", "java", "python", "perl", "go", "node", "dotnet", "ruby",
            "git", "gh"
        ]
    );
}

#[test]
fn every_proposal_meets_cores_shape_rules() {
    let (_tree, proposals) = everything();
    assert_core_shape(&proposals);
}

/// Discovery on this computer, for a manual check: run with `--ignored
/// --nocapture`. It only reads folders, and asserts the same shape rules as
/// the fixture tests; what it finds depends on what is installed.
#[test]
#[ignore = "reads this computer's install folders; run by hand"]
fn this_computer_yields_proposals_that_meet_cores_shape_rules() {
    let host = DiscoveryHost::from_environment().expect("Linux or Windows");
    let proposals = discover(&host);
    for proposal in &proposals {
        println!(
            "{} [{}] {:?} roots={:?} path={:?} variables={:?} notes={:?}",
            proposal.name(),
            proposal.family().label(),
            proposal.version(),
            proposal.read_only_roots(),
            proposal.path_entries(),
            proposal
                .environment()
                .iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>(),
            proposal.notes(),
        );
    }
    assert_core_shape(&proposals);
    assert!(proposals.len() <= MAX_PROPOSALS);
}

fn assert_core_shape(proposals: &[ToolchainProposal]) {
    let mut seen: Vec<String> = Vec::new();
    for proposal in proposals {
        let name = proposal.name();
        assert!(valid_profile_name(name), "{name}");
        assert!(!seen.iter().any(|other| other.eq_ignore_ascii_case(name)));
        seen.push(name.to_owned());
        assert!((1..=MAX_PROFILE_ROOTS).contains(&proposal.read_only_roots().len()));
        assert!(proposal.path_entries().len() <= MAX_PROFILE_PATH_ENTRIES);
        for entry in proposal.path_entries() {
            assert!(
                proposal
                    .read_only_roots()
                    .iter()
                    .any(|root| entry.starts_with(root)),
                "{entry:?} in {proposal:?}"
            );
        }
        assert!(proposal.environment().len() <= MAX_PROFILE_VARIABLES);
        for (variable, value) in proposal.environment() {
            assert!(!is_reserved_variable(variable), "{variable}");
            assert!(value.len() <= MAX_VARIABLE_VALUE_BYTES && !value.contains('\0'));
        }
        let declaration = proposal.declaration();
        assert_eq!(declaration.name, name);
        assert_eq!(declaration.read_only_roots, proposal.read_only_roots());
    }
}

#[test]
fn digests_are_stable_distinct_and_cover_every_recorded_value() {
    let (_tree, proposals) = everything();
    let (_again, repeated) = everything();
    let digests: Vec<String> = proposals.iter().map(ToolchainProposal::digest).collect();
    for digest in &digests {
        assert_eq!(digest.len(), 64);
        assert!(
            digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
    }
    let mut unique = digests.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), digests.len());
    // Another tree has other paths, so the same names digest differently.
    assert_ne!(digests[0], repeated[0].digest());
    let base = proposals[0].clone();
    let mut renamed = base.clone();
    renamed.name.push('x');
    let mut rooted = base.clone();
    rooted.read_only_roots.push(PathBuf::from("/other"));
    let mut valued = base.clone();
    valued
        .environment
        .push(("EXTRA".to_owned(), "1".to_owned()));
    for changed in [renamed, rooted, valued] {
        assert_ne!(changed.digest(), base.digest());
    }
    assert_eq!(base.clone().digest(), base.digest());
}

#[test]
fn a_host_with_nothing_installed_proposes_nothing() {
    let tree = Tree::new();
    assert!(discover(&tree.windows()).is_empty());
    let other = Tree::new();
    assert!(discover(&other.linux()).is_empty());
}

#[test]
fn installations_of_one_name_are_bounded() {
    let tree = Tree::new();
    let host = tree.linux();
    for minor in 0..20 {
        tree.file(&format!(
            "home/operator/.rustup/toolchains/1.{minor}.0-x86_64-unknown-linux-gnu/bin/rustc"
        ));
    }
    let found = discover_bounded(&host);
    assert_eq!(found.omitted, 20 - MAX_PER_NAME);
    let proposals = found.proposals;
    let rust = of_family(&proposals, ToolchainFamily::Rust);
    assert_eq!(rust.len(), MAX_PER_NAME);
    // Newest first.
    assert_eq!(rust[0], "rust");
    assert_eq!(
        named(&proposals, "rust").version(),
        Some("1.19.0-x86_64-unknown-linux-gnu")
    );
}

#[test]
fn past_the_proposal_bound_every_name_keeps_its_first_installation() {
    let candidate = |family, name: &'static str, variant: usize| {
        Candidate::new(family, name, variant.to_string())
    };
    // Listed by family: many under the first names, one under each later one.
    let mut ordered: Vec<Candidate> = Vec::new();
    for name in ["rust", "msvc", "java", "python", "perl"] {
        for variant in 0..8 {
            ordered.push(candidate(ToolchainFamily::Rust, name, variant));
        }
    }
    ordered.push(candidate(ToolchainFamily::Go, "go", 0));
    ordered.push(candidate(ToolchainFamily::Ruby, "ruby", 0));
    let keep = fair_share(&ordered, MAX_PROPOSALS);
    assert_eq!(keep.iter().filter(|kept| **kept).count(), MAX_PROPOSALS);
    let kept: Vec<(&str, &str)> = ordered
        .iter()
        .zip(&keep)
        .filter(|(_, kept)| **kept)
        .map(|(candidate, _)| (candidate.base_name, candidate.variant.as_str()))
        .collect();
    // Six rounds fill the bound: go and ruby keep their only installation,
    // and each of the five longer names keeps its first six.
    assert!(kept.contains(&("go", "0")) && kept.contains(&("ruby", "0")));
    assert!(kept.contains(&("perl", "5")) && !kept.contains(&("rust", "6")));
    // The list keeps its order.
    assert_eq!(kept.first(), Some(&("rust", "0")));
    assert_eq!(kept.last(), Some(&("ruby", "0")));
    assert_eq!(fair_share(&ordered[..3], MAX_PROPOSALS), [true, true, true]);
}

#[test]
fn a_long_listing_keeps_the_first_directories_by_name_after_filtering() {
    let tree = Tree::new();
    let lib = tree.dir("usr/lib");
    for index in 0..MAX_LISTED_ENTRIES + 88 {
        tree.dir(&format!("usr/lib/aa-{index:04}"));
    }
    tree.file("usr/lib/go-file");
    // Sorts after every `aa-` directory, so a cut before the filter could
    // lose it whatever order the filesystem lists entries in.
    tree.dir("usr/lib/go-1.22");
    let all = child_directories(&lib);
    assert_eq!(all.len(), MAX_LISTED_ENTRIES);
    assert_eq!(all.first(), Some(&tree.path("usr/lib/aa-0000")));
    assert!(all.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(
        child_directories_named(&lib, "GO"),
        [tree.path("usr/lib/go-1.22")]
    );
}

#[cfg(unix)]
#[test]
fn a_root_that_is_a_link_is_not_proposed() {
    let tree = Tree::new();
    let host = tree.linux();
    // Outside every standard location, so only `JAVA_HOME` leads here.
    let jdk = "srv/jdk-21";
    tree.file(&format!("{jdk}/bin/java"));
    tree.file(&format!("{jdk}/bin/javac"));
    std::os::unix::fs::symlink(tree.path(jdk), tree.path("srv/java-current")).expect("link");
    let linked = discover(&host.clone().with_java_home(tree.path("srv/java-current")));
    assert!(of_family(&linked, ToolchainFamily::Java).is_empty());
    let real = discover(&host.with_java_home(tree.path(jdk)));
    assert_eq!(of_family(&real, ToolchainFamily::Java), ["java"]);
    assert_eq!(
        named(&real, "java").read_only_roots(),
        [tree.path(jdk), tree.path("usr")]
    );
}

/// A FIFO where an installer file belongs is refused before it is opened, so
/// it cannot block discovery. Discovery runs in a child process, so a
/// regression fails at a deadline instead of hanging the test run.
#[cfg(target_os = "linux")]
#[test]
fn a_fifo_at_an_installer_file_does_not_block_discovery() {
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    const CHILD_MARKER: &str = "OMGCODE_DISCOVERY_FIFO_CHILD";
    const DEADLINE: Duration = Duration::from_secs(5);
    const POLL: Duration = Duration::from_millis(10);

    if std::env::var_os(CHILD_MARKER).is_some() {
        let tree = Tree::new();
        let host = tree.linux();
        tree.file("usr/local/go/bin/go");
        tree.dir("usr/local/go/src/runtime");
        let status = Command::new("mkfifo")
            .arg(tree.path("usr/local/go/VERSION"))
            .status()
            .expect("create FIFO fixture");
        assert!(status.success(), "mkfifo must create the fixture");
        assert_eq!(of_family(&discover(&host), ToolchainFamily::Go), ["go"]);
        return;
    }

    let executable = std::env::current_exe().expect("locate the unit test executable");
    let mut child = Command::new(executable)
        .arg("--exact")
        .arg("toolchain_discovery::tests::a_fifo_at_an_installer_file_does_not_block_discovery")
        .env(CHILD_MARKER, "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start bounded FIFO child");
    let deadline = Instant::now() + DEADLINE;
    loop {
        match child.try_wait().expect("check FIFO child status") {
            Some(status) => {
                assert!(status.success(), "the FIFO child must finish discovery");
                break;
            }
            None if Instant::now() < deadline => thread::sleep(POLL),
            None => {
                child.kill().expect("terminate hung FIFO child");
                let _ = child.wait().expect("reap FIFO child");
                panic!("discovery blocked on a FIFO past the five-second deadline");
            }
        }
    }
}

#[test]
fn names_keep_to_cores_rule_and_never_repeat() {
    assert_eq!(profile_name("java", "21"), "java-21");
    assert_eq!(
        profile_name("rust", "nightly 2026/01+x"),
        "rust-nightly-2026-01-x"
    );
    assert_eq!(profile_name("node", ""), "node");
    assert_eq!(profile_name("go", "..."), "go");
    let long = profile_name("rust", &"a".repeat(100));
    assert_eq!(long.len(), MAX_PROFILE_NAME_CHARS);
    assert!(valid_profile_name(&long));
    let taken = vec!["node".to_owned(), "NODE-2".to_owned()];
    assert_eq!(unique_name("node", &taken), "node-3");
    assert_eq!(
        unique_name(&long, std::slice::from_ref(&long)).len(),
        MAX_PROFILE_NAME_CHARS
    );
}

#[test]
fn versions_compare_by_their_numbers() {
    assert!(version_key("1.99.1") > version_key("1.9.2"));
    assert!(version_key("10.0.26100.0") > version_key("10.0.22621.0"));
    assert!(version_key("") < version_key("0"));
}
