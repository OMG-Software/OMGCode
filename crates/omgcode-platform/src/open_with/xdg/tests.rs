use std::fs;
use std::time::{Duration, Instant};

use super::*;

/// Write `contents` to a new executable script at `path`, mode 0755, without
/// this test process ever holding the file open: a single-threaded `sh`
/// writes it and has exited before this returns. A file written here could
/// still be open for writing in a child another test cloned meanwhile, and
/// Linux refuses to run it with `ETXTBSY`. This is `omgcode-core`'s test
/// support design; a retried launch would hide the race.
fn write_script(path: &Path, contents: &str) {
    let status = Command::new("/bin/sh")
        .args([
            "-c",
            r#"printf '%s' "$1" > "$2" && chmod 755 "$2""#,
            "write_script",
        ])
        .arg(contents)
        .arg(path)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .status()
        .expect("start sh to write the script");
    assert!(status.success(), "sh wrote the script: {status}");
}

/// A desktop session in a temporary folder: one data folder, one
/// configuration folder, and one `PATH` folder of fake programs.
struct Session {
    _root: tempfile::TempDir,
    data: PathBuf,
    config: PathBuf,
    bin: PathBuf,
    dirs: Dirs,
}

impl Session {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary folder");
        let data = root.path().join("data");
        let config = root.path().join("config");
        let bin = root.path().join("bin");
        for folder in [
            &data.join("applications"),
            &data.join("mime"),
            &config,
            &bin,
        ] {
            fs::create_dir_all(folder).expect("create folder");
        }
        let dirs = Dirs {
            data: vec![data.clone()],
            config: vec![config.clone()],
            desktops: vec!["KDE".to_owned()],
            path: vec![bin.clone()],
            locale: Some("de_DE".to_owned()),
        };
        let session = Self {
            _root: root,
            data,
            config,
            bin,
            dirs,
        };
        session.write(
            "mime/globs2",
            "# weight:type:glob\n\
             50:text/rust:*.rs\n\
             50:text/x-makefile:Makefile\n\
             50:application/json:*.json\n\
             60:text/x-readme:README*\n\
             50:image/png:*.png\n\
             50:text/x-exact:*.CS:cs\n\
             10:text/x-low:*.json\n",
        );
        session.write(
            "mime/subclasses",
            "application/json application/javascript\n",
        );
        session.write("mime/aliases", "text/x-rust text/rust\n");
        session
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.data.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, text).expect("write file");
    }

    fn program(&self, name: &str) -> PathBuf {
        let path = self.bin.join(name);
        write_script(&path, "#!/bin/sh\nexit 0\n");
        path
    }

    fn app(&self, id: &str, body: &str) {
        self.write(
            &format!("applications/{id}"),
            &format!("[Desktop Entry]\n{body}"),
        );
    }

    fn mimeapps(&self, text: &str) {
        fs::write(self.config.join("mimeapps.list"), text).expect("write mimeapps.list");
    }

    fn ids(&self, file: &str, text: bool) -> Vec<String> {
        handlers(&self.dirs, Path::new(file), text)
            .into_iter()
            .map(|handler| handler.id)
            .collect()
    }
}

fn args(value: &str) -> Vec<String> {
    split_exec(value)
        .expect("parses")
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

#[test]
fn exec_values_split_on_spaces_and_keep_quoted_spaces_and_escapes() {
    assert_eq!(args("kate -b %U"), ["kate", "-b", "%U"]);
    assert_eq!(args("\"/opt/My App/run\"  %f"), ["/opt/My App/run", "%f"]);
    assert_eq!(
        args(r#"sh "a \"b\" \$c \\d \x""#),
        ["sh", r#"a "b" $c \d \x"#]
    );
    assert_eq!(args("\"\""), [""]);
    assert!(split_exec("app \"unterminated").is_none());
    assert!(split_exec("app \"trailing\\").is_none());
}

#[test]
fn exec_arguments_remember_whether_a_token_was_quoted() {
    let marked = split_exec(r#"a "b %f" c%f "" d"e""#).expect("parses");
    let flags: Vec<bool> = marked.iter().map(|(_, quoted)| *quoted).collect();
    assert_eq!(flags, [false, true, false, true, true]);
}

#[test]
fn string_escapes_are_undone_before_the_exec_rules() {
    assert_eq!(unescape(r"a\sb\tc\\d\;e"), "a b\tc\\d\\;e");
    let keys = entry_group("[Desktop Entry]\nExec=prog\\s--x \\\\\\\\\n[Other]\nExec=no\n");
    assert_eq!(keys.get("Exec").map(String::as_str), Some("prog --x \\\\"));
}

fn launch_of(arguments: &[&str]) -> Launch {
    Launch {
        program: PathBuf::from("/bin/true"),
        arguments: arguments
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect(),
        icon: Some("kate".to_owned()),
        name: "Kate".to_owned(),
        entry_file: PathBuf::from("/apps/kate.desktop"),
        working_folder: None,
    }
}

fn expanded(arguments: &[&str]) -> Option<Vec<String>> {
    expand(&launch_of(arguments), Path::new("/ws/a b.txt")).map(|out| {
        out.into_iter()
            .map(|argument| argument.into_string().expect("unicode"))
            .collect()
    })
}

#[test]
fn field_codes_expand_to_the_one_file_and_unknown_codes_refuse_the_entry() {
    assert_eq!(
        expanded(&["-b", "%U"]).expect("ok"),
        ["-b", "file:///ws/a%20b.txt"]
    );
    assert_eq!(
        expanded(&["--url=%u", "%f"]).expect("ok"),
        ["--url=file:///ws/a%20b.txt", "/ws/a b.txt"]
    );
    assert_eq!(
        expanded(&["--file=%f"]).expect("ok"),
        ["--file=/ws/a b.txt"]
    );
    assert_eq!(
        expanded(&["%i", "%c", "%k"]).expect("ok"),
        [
            "--icon",
            "kate",
            "Kate",
            "/apps/kate.desktop",
            "/ws/a b.txt"
        ]
    );
    assert_eq!(
        expanded(&["100%%", "%d%N", "%m"]).expect("ok"),
        ["100%", "/ws/a b.txt"]
    );
    // Flatpak's forwarding markers pass through for `flatpak run` to read.
    assert_eq!(
        expanded(&["@@u", "%U", "@@"]).expect("ok"),
        ["@@u", "file:///ws/a%20b.txt", "@@"]
    );
    // An empty argument in the entry stays one; only deprecated codes vanish.
    assert_eq!(
        expanded(&["--label", "", "%f"]).expect("ok"),
        ["--label", "", "/ws/a b.txt"]
    );
    assert!(expanded(&["--files=%F"]).is_none());
    assert!(expanded(&["%x"]).is_none());
    assert!(expanded(&["trailing%"]).is_none());
}

#[test]
fn a_path_with_shell_syntax_stays_one_literal_argument() {
    let file = Path::new("/ws/$(touch pwned); rm -rf ~ `id`.txt");
    let out = expand(&launch_of(&["%f"]), file).expect("expands");
    assert_eq!(out, [file.as_os_str().to_owned()]);
}

#[test]
fn globs_match_whole_names_with_weight_then_length_and_case_rules() {
    let session = Session::new();
    let glob = |name: &str| glob_type(&session.dirs, name);
    assert_eq!(glob("main.rs").as_deref(), Some("text/rust"));
    assert_eq!(glob("MAIN.RS").as_deref(), Some("text/rust"));
    assert_eq!(glob("Makefile").as_deref(), Some("text/x-makefile"));
    assert_eq!(glob("README.md").as_deref(), Some("text/x-readme"));
    assert_eq!(glob("data.json").as_deref(), Some("application/json"));
    assert_eq!(glob("Thing.CS").as_deref(), Some("text/x-exact"));
    assert_eq!(glob("thing.cs"), None);
    assert_eq!(glob("main.rs.orig"), None);
    assert!(glob_matches("a*b?c", "axxbyc", true));
    assert!(!glob_matches("a*b?c", "axxbc", true));
    assert!(!glob_matches("*.[ch]", "x.c", true));
}

#[test]
fn mime_types_follow_aliases_parents_and_the_text_hint() {
    let session = Session::new();
    let types = |name: &str, text: bool| mime_types(&session.dirs, name, text);
    assert_eq!(
        types("data.json", false),
        ["application/json", "application/javascript"]
    );
    assert_eq!(
        types("data.json", true),
        ["application/json", "application/javascript", "text/plain"]
    );
    assert_eq!(types("main.rs", false), ["text/rust", "text/plain"]);
    assert_eq!(types("notes", true), ["text/plain"]);
    assert_eq!(types("blob", false), ["application/octet-stream"]);
    session.write("mime/globs2", "50:text/x-rust:*.rs\n");
    assert_eq!(types("main.rs", false), ["text/rust", "text/plain"]);
}

#[test]
fn handlers_put_the_default_first_then_added_then_matching_entries_by_name() {
    let session = Session::new();
    for program in ["kate", "kwrite", "gedit", "code", "viewer"] {
        session.program(program);
    }
    session.app(
        "org.kde.kate.desktop",
        "Type=Application\nName=Kate\nExec=kate -b %U\nMimeType=text/plain;\n",
    );
    session.app(
        "org.kde.kwrite.desktop",
        "Type=Application\nName=KWrite\nName[de]=KSchreib\nExec=kwrite %U\nMimeType=text/plain;text/rust;\n",
    );
    session.app(
        "gedit.desktop",
        "Type=Application\nName=Gedit\nExec=gedit %U\nMimeType=text/plain;\n",
    );
    session.app(
        "code.desktop",
        "Type=Application\nName=Code\nExec=code %F\n",
    );
    session.app(
        "viewer.desktop",
        "Type=Application\nName=Viewer\nExec=viewer %f\nMimeType=image/png;\n",
    );
    session.mimeapps(
        "[Default Applications]\ntext/plain=missing.desktop;gedit.desktop;\n\
         [Added Associations]\ntext/rust=code.desktop;\n",
    );
    assert_eq!(
        session.ids("/ws/main.rs", false),
        [
            "gedit.desktop",
            "code.desktop",
            "org.kde.kwrite.desktop",
            "org.kde.kate.desktop",
        ]
    );
    let list = handlers(&session.dirs, Path::new("/ws/main.rs"), false);
    let first = list.first().expect("a handler");
    assert!(first.default);
    assert_eq!(first.program, session.bin.join("gedit").to_string_lossy());
    assert!(list.iter().skip(1).all(|handler| !handler.default));
    let kwrite = list
        .iter()
        .find(|handler| handler.id == "org.kde.kwrite.desktop")
        .expect("kwrite");
    assert_eq!(kwrite.name, "KSchreib");
    assert_eq!(session.ids("/ws/picture.png", false), ["viewer.desktop"]);
    assert!(session.ids("/ws/blob", false).is_empty());
}

#[test]
fn removed_associations_hidden_terminal_and_missing_programs_are_not_offered() {
    let session = Session::new();
    session.program("good");
    session.program("vim");
    let plain = "MimeType=text/plain;\n";
    session.app(
        "good.desktop",
        &format!("Type=Application\nName=Good\nExec=good\n{plain}"),
    );
    session.app(
        "removed.desktop",
        &format!("Type=Application\nName=Removed\nExec=good\n{plain}"),
    );
    session.app(
        "hidden.desktop",
        &format!("Type=Application\nName=H\nExec=good\nHidden=true\n{plain}"),
    );
    session.app(
        "nodisplay.desktop",
        &format!("Type=Application\nName=N\nExec=good\nNoDisplay=true\n{plain}"),
    );
    session.app(
        "vim.desktop",
        &format!("Type=Application\nName=Vim\nExec=vim %F\nTerminal=true\n{plain}"),
    );
    session.app(
        "missing.desktop",
        &format!("Type=Application\nName=M\nExec=nowhere %f\n{plain}"),
    );
    session.app(
        "tryexec.desktop",
        &format!("Type=Application\nName=T\nExec=good\nTryExec=nowhere\n{plain}"),
    );
    session.app(
        "gnome.desktop",
        &format!("Type=Application\nName=G\nExec=good\nOnlyShowIn=GNOME;\n{plain}"),
    );
    session.app(
        "notkde.desktop",
        &format!("Type=Application\nName=K\nExec=good\nNotShowIn=KDE;\n{plain}"),
    );
    session.app(
        "link.desktop",
        &format!("Type=Link\nName=L\nURL=https://example.test\n{plain}"),
    );
    session.app(
        "badcode.desktop",
        &format!("Type=Application\nName=B\nExec=good %z\n{plain}"),
    );
    session.app(
        "relative.desktop",
        &format!("Type=Application\nName=R\nExec=bin/good\n{plain}"),
    );
    session.mimeapps("[Removed Associations]\ntext/plain=removed.desktop;\n");
    assert_eq!(session.ids("/ws/notes.txt", true), ["good.desktop"]);
}

#[test]
fn an_entry_that_would_put_the_path_into_shell_code_is_not_offered() {
    let session = Session::new();
    for program in ["editor", "sh", "bash", "python3.12", "env"] {
        session.program(program);
    }
    let plain = "MimeType=text/plain;\n";
    let entries = [
        ("shq", "sh -c \"editor %f\""),
        ("bashq", "bash -c 'x %F'"),
        ("quoted", "editor \"--file=%f\""),
        ("quotedu", "editor \"--url=%u\""),
        ("quotedwhole", "editor \"%U\""),
        ("shunq", "sh -c editor%f"),
        ("shwhole", "sh -c %f"),
        ("py", "python3.12 -c %f"),
        ("env", "env sh -c %f"),
    ];
    for (id, exec) in entries {
        session.app(
            &format!("{id}.desktop"),
            &format!("Type=Application\nName={id}\nExec={exec}\n{plain}"),
        );
    }
    for (id, exec) in [
        ("embedded", "editor --file=%f"),
        ("plain", "editor %f"),
        ("uri", "editor %U"),
        ("shnofile", "sh -c \"editor\""),
    ] {
        session.app(
            &format!("{id}.desktop"),
            &format!("Type=Application\nName={id}\nExec={exec}\n{plain}"),
        );
    }
    let mut ids = session.ids("/ws/notes.txt", true);
    ids.sort();
    assert_eq!(
        ids,
        [
            "embedded.desktop",
            "plain.desktop",
            "shnofile.desktop",
            "uri.desktop"
        ]
    );
}

#[test]
fn a_quoted_program_path_with_spaces_still_parses() {
    let dirs = Session::new().dirs;
    let text = "[Desktop Entry]\nType=Application\nName=App\nExec=\"/bin/true\" %U\n";
    let entry = parse_entry(&dirs, "a.desktop", Path::new("/a.desktop"), text).expect("offered");
    assert_eq!(entry.launch.arguments, ["%U"]);
}

#[test]
fn the_first_folder_wins_an_identifier_and_a_hidden_entry_shadows_it() {
    let session = Session::new();
    session.program("good");
    let home = session._root.path().join("home-data");
    fs::create_dir_all(home.join("applications/kde")).expect("create home applications");
    fs::write(
        home.join("applications/good.desktop"),
        "[Desktop Entry]\nType=Application\nName=Good\nHidden=true\n",
    )
    .expect("write hiding entry");
    fs::write(
        home.join("applications/kde/nested.desktop"),
        "[Desktop Entry]\nType=Application\nName=Nested\nExec=good\nMimeType=text/plain;\n",
    )
    .expect("write nested entry");
    session.app(
        "good.desktop",
        "Type=Application\nName=Good\nExec=good\nMimeType=text/plain;\n",
    );
    let mut dirs = session.dirs.clone();
    dirs.data.insert(0, home);
    let ids: Vec<String> = handlers(&dirs, Path::new("/ws/a.txt"), true)
        .into_iter()
        .map(|handler| handler.id)
        .collect();
    assert_eq!(ids, ["kde-nested.desktop"]);
}

#[test]
fn at_most_the_bound_of_handlers_is_returned() {
    let session = Session::new();
    session.program("good");
    for index in 0..(MAX_HANDLERS + 5) {
        session.app(
            &format!("app{index:02}.desktop"),
            &format!("Type=Application\nName=App {index:02}\nExec=good\nMimeType=text/plain;\n"),
        );
    }
    assert_eq!(session.ids("/ws/a.txt", true).len(), MAX_HANDLERS);
}

#[test]
fn locales_drop_encoding_and_modifier() {
    assert_eq!(locale_of("en_GB.UTF-8@euro").as_deref(), Some("en_GB"));
    assert_eq!(locale_of("C.UTF-8"), None);
    assert_eq!(locale_of("POSIX"), None);
}

#[test]
fn a_launch_runs_the_program_directly_with_the_file_as_one_argument() {
    let session = Session::new();
    let out = session.bin.join("out.txt");
    write_script(
        &session.bin.join("record"),
        &format!(
            "#!/bin/sh\npwd > '{0}.tmp'\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{0}.tmp'; done\nmv '{0}.tmp' '{0}'\n",
            out.display()
        ),
    );
    session.app(
        "record.desktop",
        "Type=Application\nName=Record\nExec=record --open %f\nMimeType=text/plain;\n",
    );
    let handler = handlers(&session.dirs, Path::new("/ws/x.txt"), true)
        .into_iter()
        .next()
        .expect("the recorder is offered");
    let folder = session._root.path().join("work dir");
    fs::create_dir_all(&folder).expect("create working folder");
    let marker = folder.join("pwned");
    let file = folder.join("$(touch pwned) `touch pwned`.txt");
    launch(&handler.launch, &file, &folder).expect("launches");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !out.exists() {
        assert!(Instant::now() < deadline, "the program did not run");
        std::thread::sleep(Duration::from_millis(20));
    }
    let recorded = fs::read_to_string(&out).expect("read record");
    let lines: Vec<&str> = recorded.lines().collect();
    assert_eq!(
        lines,
        [
            folder.to_str().expect("unicode"),
            "--open",
            file.to_str().expect("unicode")
        ]
    );
    assert!(!marker.exists(), "no shell may interpret the path");
}

#[test]
fn a_program_that_cannot_start_is_reported() {
    let session = Session::new();
    let program = session.program("gone");
    session.app(
        "gone.desktop",
        "Type=Application\nName=Gone\nExec=gone %f\nMimeType=text/plain;\n",
    );
    let handler = handlers(&session.dirs, Path::new("/ws/x.txt"), true)
        .into_iter()
        .next()
        .expect("offered while the program exists");
    fs::remove_file(program).expect("remove program");
    assert_eq!(
        launch(
            &handler.launch,
            Path::new("/ws/x.txt"),
            session._root.path()
        ),
        Err(super::super::OpenWithError::LaunchFailed)
    );
}

#[test]
fn a_file_uri_percent_encodes_every_byte_but_unreserved_ones() {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::OsStr::from_bytes(b"/ws/r\xe9sum\xc3\xa9 #1?.txt");
    assert_eq!(
        file_uri(Path::new(name)),
        OsString::from("file:///ws/r%E9sum%C3%A9%20%231%3F.txt")
    );
}

#[test]
fn a_users_added_association_is_offered_despite_a_lower_removal() {
    // Given an entry the user adds for text/plain, which a system list of
    // lower precedence removes.
    let session = Session::new();
    session.program("good");
    session.app(
        "editor.desktop",
        "Type=Application\nName=Editor\nExec=good\nMimeType=text/plain;\n",
    );
    session.mimeapps("[Added Associations]\ntext/plain=editor.desktop;\n");
    session.write(
        "applications/mimeapps.list",
        "[Removed Associations]\ntext/plain=editor.desktop;\n",
    );

    // Then the user's association wins; the removal only hides the entry's
    // own MimeType match, which is of lower precedence still.
    assert_eq!(session.ids("/ws/notes.txt", true), ["editor.desktop"]);

    // And with no addition, the removal hides it.
    session.mimeapps("");
    assert!(session.ids("/ws/notes.txt", true).is_empty());
}

#[test]
fn a_fifo_among_the_entries_is_skipped_without_blocking() {
    let session = Session::new();
    session.program("good");
    let fifo = session.data.join("applications").join("pipe.desktop");
    let made = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(made.success(), "mkfifo: {made}");
    session.app(
        "good.desktop",
        "Type=Application\nName=Good\nExec=good\nMimeType=text/plain;\n",
    );
    // A blocking open of the FIFO would never return; the test's own runner
    // timeout is the bound.
    assert_eq!(session.ids("/ws/a.txt", true), ["good.desktop"]);
}

#[test]
fn every_directory_entry_counts_against_the_scan_budget() {
    let root = tempfile::tempdir().expect("temporary folder");
    let applications = root.path().join("applications");
    fs::create_dir_all(&applications).expect("applications");
    for index in 0..10 {
        fs::write(applications.join(format!("other{index}.txt")), "").expect("other file");
    }
    let dirs = Dirs {
        data: vec![root.path().to_path_buf()],
        config: Vec::new(),
        desktops: Vec::new(),
        path: Vec::new(),
        locale: None,
    };
    let mut entries = Entries {
        valid: Vec::new(),
        by_id: HashMap::new(),
    };
    let mut budget = 4;
    entries.scan(&dirs, &applications, &applications, 0, &mut budget);
    assert_eq!(budget, 0, "files that are not desktop entries still count");
}

#[test]
fn a_linked_folder_is_not_scanned_but_a_linked_entry_is_read() {
    let session = Session::new();
    session.program("good");
    let outside = session._root.path().join("outside");
    fs::create_dir_all(&outside).expect("outside folder");
    fs::write(
        outside.join("escaped.desktop"),
        "[Desktop Entry]\nType=Application\nName=Escaped\nExec=good\nMimeType=text/plain;\n",
    )
    .expect("write outside entry");
    fs::write(
        outside.join("target.desktop"),
        "[Desktop Entry]\nType=Application\nName=Linked\nExec=good\nMimeType=text/plain;\n",
    )
    .expect("write link target");
    let applications = session.data.join("applications");
    std::os::unix::fs::symlink(&outside, applications.join("extra")).expect("link a folder");
    std::os::unix::fs::symlink(
        outside.join("target.desktop"),
        applications.join("linked.desktop"),
    )
    .expect("link an entry");
    assert_eq!(session.ids("/ws/a.txt", true), ["linked.desktop"]);
}

#[test]
fn an_oversized_folder_cannot_hide_the_folders_after_it() {
    let session = Session::new();
    session.program("good");
    let crowded = session._root.path().join("crowded");
    fs::create_dir_all(crowded.join("applications")).expect("crowded applications");
    for index in 0..40 {
        fs::write(
            crowded.join(format!("applications/other{index:02}.txt")),
            "",
        )
        .expect("other file");
    }
    session.app(
        "good.desktop",
        "Type=Application\nName=Good\nExec=good\nMimeType=text/plain;\n",
    );
    let mut dirs = session.dirs.clone();
    dirs.data.insert(0, crowded);
    // Ten entries for two folders: the crowded one stops at five, and the
    // session's folder still gets its share.
    let entries = Entries::load_within(&dirs, 10);
    assert!(entries.get("good.desktop").is_some());
}

#[test]
fn a_folder_passes_its_unused_share_to_the_next() {
    let session = Session::new();
    session.program("good");
    let sparse = session._root.path().join("sparse");
    fs::create_dir_all(sparse.join("applications")).expect("sparse applications");
    for index in 0..6 {
        session.app(
            &format!("app{index}.desktop"),
            &format!("Type=Application\nName=App {index}\nExec=good\nMimeType=text/plain;\n"),
        );
    }
    let mut dirs = session.dirs.clone();
    dirs.data.insert(0, sparse);
    // The empty first folder uses none of its five, so the second reads six.
    let entries = Entries::load_within(&dirs, 10);
    for index in 0..6 {
        assert!(
            entries.get(&format!("app{index}.desktop")).is_some(),
            "app{index}"
        );
    }
}
