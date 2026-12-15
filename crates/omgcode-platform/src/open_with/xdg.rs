//! Handlers from XDG desktop entries and the shared MIME database (ADR-0155).
//!
//! The files read here are the operator's own and the system's: desktop
//! entries under each `applications` folder of `$XDG_DATA_HOME` and
//! `$XDG_DATA_DIRS`, `mimeapps.list` under the configuration and data folders,
//! and `mime/globs2`, `mime/aliases`, and `mime/subclasses` under the data
//! folders. None comes from a workspace. Each read is bounded, and a file that
//! cannot be read or parsed is skipped.
//!
//! The file's MIME type comes from its name only, through the glob table; its
//! content is not sniffed here. The caller says whether it read as text.
//!
//! A launch runs the entry's `Exec` program directly, never through a shell,
//! with its field codes expanded as the Desktop Entry Specification says. The
//! program is resolved to an absolute path when the list is built, so the
//! confirmation names what runs.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Handler, MAX_HANDLERS};

/// The largest desktop entry read.
const MAX_ENTRY_BYTES: u64 = 64 * 1024;
/// The largest `mimeapps.list`, `aliases`, or `subclasses` file read.
const MAX_LIST_BYTES: u64 = 1024 * 1024;
/// The largest `globs2` file read.
const MAX_GLOBS_BYTES: u64 = 4 * 1024 * 1024;
/// The most directory entries examined across every `applications` folder,
/// whatever their kind. Each data folder gets an equal share of what is
/// left, so one oversized folder cannot hide the folders after it.
const MAX_ENTRY_FILES: usize = 8192;
/// How deep below an `applications` folder entries are looked for.
const MAX_ENTRY_DEPTH: usize = 3;
/// The most MIME types considered for one file: its own and its ancestors.
const MAX_TYPES: usize = 16;

const TEXT_PLAIN: &str = "text/plain";
const OCTET_STREAM: &str = "application/octet-stream";

/// The folders and settings of the operator's desktop session that decide
/// which handlers are offered.
#[derive(Clone, Debug, Default)]
pub(super) struct Dirs {
    /// `$XDG_DATA_HOME`, then each of `$XDG_DATA_DIRS`.
    data: Vec<PathBuf>,
    /// `$XDG_CONFIG_HOME`, then each of `$XDG_CONFIG_DIRS`.
    config: Vec<PathBuf>,
    /// `$XDG_CURRENT_DESKTOP`, split at `:`.
    desktops: Vec<String>,
    /// The absolute folders of `$PATH`.
    path: Vec<PathBuf>,
    /// The message locale, such as `en_GB`, without encoding or modifier.
    locale: Option<String>,
}

impl Dirs {
    /// The folders as the operator's environment names them, with the
    /// specification's defaults. Relative folders are ignored.
    pub(super) fn from_env() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let home = var("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute());
        let single = |name: &str, below_home: &str| {
            var(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| home.as_ref().map(|home| home.join(below_home)))
        };
        let list = |name: &str, default: &str| -> Vec<PathBuf> {
            let value = var(name).unwrap_or_else(|| OsString::from(default));
            std::env::split_paths(&value)
                .filter(|path| path.is_absolute())
                .collect()
        };
        let mut data: Vec<PathBuf> = single("XDG_DATA_HOME", ".local/share")
            .into_iter()
            .collect();
        data.extend(list("XDG_DATA_DIRS", "/usr/local/share:/usr/share"));
        let mut config: Vec<PathBuf> = single("XDG_CONFIG_HOME", ".config").into_iter().collect();
        config.extend(list("XDG_CONFIG_DIRS", "/etc/xdg"));
        let desktops = std::env::var("XDG_CURRENT_DESKTOP")
            .map(|value| {
                value
                    .split(':')
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let path = var("PATH")
            .map(|value| {
                std::env::split_paths(&value)
                    .filter(|path| path.is_absolute())
                    .collect()
            })
            .unwrap_or_default();
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
            .and_then(|value| locale_of(&value));
        Self {
            data: dedupe(data),
            config: dedupe(config),
            desktops,
            path,
            locale,
        }
    }
}

fn dedupe(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

/// `en_GB` from `en_GB.UTF-8@euro`; `None` for `C` and `POSIX`.
fn locale_of(value: &str) -> Option<String> {
    let base = value.split(['.', '@']).next().unwrap_or_default();
    if base.is_empty() || base == "C" || base == "POSIX" {
        None
    } else {
        Some(base.to_owned())
    }
}

/// What a launch needs, taken from the desktop entry when the list was built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Launch {
    /// The resolved, absolute program.
    program: PathBuf,
    /// The `Exec` arguments after the program, field codes not yet expanded.
    arguments: Vec<String>,
    /// The entry's `Icon`, for `%i`.
    icon: Option<String>,
    /// The entry's (localized) name, for `%c`.
    name: String,
    /// The desktop entry file, for `%k`.
    entry_file: PathBuf,
    /// The entry's absolute `Path`, if any.
    working_folder: Option<PathBuf>,
}

/// The handlers for `file`; see [`super::handlers`].
pub(super) fn handlers(dirs: &Dirs, file: &Path, text: bool) -> Vec<Handler> {
    let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
        return Vec::new();
    };
    let types = mime_types(dirs, name, text);
    let entries = Entries::load(dirs);
    let associations = Associations::load(dirs, &types, &entries);
    let mut chosen: Vec<Handler> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut push = |id: &str, default: bool, chosen: &mut Vec<Handler>| {
        if chosen.len() >= MAX_HANDLERS || seen.contains(id) {
            return;
        }
        if let Some(entry) = entries.get(id) {
            seen.insert(entry.id.as_str());
            chosen.push(entry.handler(default));
        }
    };
    if let Some(default) = &associations.default {
        push(default, true, &mut chosen);
    }
    for id in &associations.added {
        push(id, false, &mut chosen);
    }
    let mut matching: Vec<&Entry> = Vec::new();
    for mime in &types {
        let mut for_type: Vec<&Entry> = entries
            .valid
            .iter()
            .filter(|entry| entry.mime.iter().any(|listed| listed == mime))
            .filter(|entry| {
                !associations
                    .removed
                    .contains(&(mime.clone(), entry.id.clone()))
            })
            .collect();
        for_type.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.id.clone()));
        matching.extend(for_type);
    }
    for entry in matching {
        push(&entry.id, false, &mut chosen);
    }
    chosen
}

/// Start `launch` on `file`; see [`super::launch`].
pub(super) fn launch(
    launch: &Launch,
    file: &Path,
    folder: &Path,
) -> Result<(), super::OpenWithError> {
    let arguments = expand(launch, file).ok_or(super::OpenWithError::LaunchFailed)?;
    let folder = launch
        .working_folder
        .as_deref()
        .filter(|path| path.is_dir())
        .unwrap_or(folder);
    let mut child = Command::new(&launch.program)
        .args(arguments)
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // A group of its own, so a signal to OMGCode's group does not reach it.
        .process_group(0)
        .spawn()
        .map_err(|_| super::OpenWithError::LaunchFailed)?;
    // Reap the application when it ends, so it does not linger as a zombie.
    // Its exit status is not reported: it belongs to the operator's desktop
    // session. If no thread can be started the child is still running and is
    // only reaped when OMGCode exits; the launch itself succeeded.
    let _reaper = std::thread::Builder::new()
        .name("omgcode-open-with".to_owned())
        .spawn(move || {
            // The status is not reported; a failed wait leaves nothing to do.
            let _status = child.wait();
        });
    Ok(())
}

// ----- MIME types -----

/// The file's MIME type and its ancestors, most specific first.
fn mime_types(dirs: &Dirs, name: &str, text: bool) -> Vec<String> {
    let found = glob_type(dirs, name);
    let first = match found {
        Some(found) => canonical(dirs, &found),
        None if text => TEXT_PLAIN.to_owned(),
        None => OCTET_STREAM.to_owned(),
    };
    let parents = read_pairs(dirs, "mime/subclasses");
    let mut types = vec![first];
    let mut index = 0;
    while index < types.len() && types.len() < MAX_TYPES {
        let current = types.get(index).cloned().unwrap_or_default();
        for (child, parent) in &parents {
            if *child == current && !types.contains(parent) && types.len() < MAX_TYPES {
                types.push(parent.clone());
            }
        }
        index += 1;
    }
    // Every text type is a kind of text/plain.
    let is_text_type = types.iter().any(|mime| mime.starts_with("text/"));
    if (text || is_text_type) && !types.iter().any(|mime| mime == TEXT_PLAIN) {
        types.push(TEXT_PLAIN.to_owned());
    }
    // Applications for any file at all would crowd out the useful ones.
    if types.len() > 1 {
        types.retain(|mime| mime != OCTET_STREAM);
    }
    types
}

/// The alias's canonical type, or `mime` itself.
fn canonical(dirs: &Dirs, mime: &str) -> String {
    read_pairs(dirs, "mime/aliases")
        .into_iter()
        .find(|(alias, _)| alias == mime)
        .map_or_else(|| mime.to_owned(), |(_, canonical)| canonical)
}

/// The pairs of a two-column MIME file from every data folder.
fn read_pairs(dirs: &Dirs, relative: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for folder in &dirs.data {
        let Some(text) = read_bounded(&folder.join(relative), MAX_LIST_BYTES) else {
            continue;
        };
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            if let (Some(left), Some(right), None) = (parts.next(), parts.next(), parts.next())
                && !left.starts_with('#')
            {
                pairs.push((left.to_owned(), right.to_owned()));
            }
        }
    }
    pairs
}

/// The best glob match for `name`: highest weight, then longest pattern.
fn glob_type(dirs: &Dirs, name: &str) -> Option<String> {
    let mut best: Option<(u32, usize, String)> = None;
    for folder in &dirs.data {
        let Some(text) = read_bounded(&folder.join("mime/globs2"), MAX_GLOBS_BYTES) else {
            continue;
        };
        for line in text.lines() {
            if line.starts_with('#') {
                continue;
            }
            let mut fields = line.splitn(4, ':');
            let (Some(weight), Some(mime), Some(pattern)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let case_sensitive = fields
                .next()
                .is_some_and(|flags| flags.split(',').any(|flag| flag == "cs"));
            let Ok(weight) = weight.parse::<u32>() else {
                continue;
            };
            if mime.starts_with("__") || !glob_matches(pattern, name, case_sensitive) {
                continue;
            }
            let better = best.as_ref().is_none_or(|(best_weight, best_length, _)| {
                (weight, pattern.len()) > (*best_weight, *best_length)
            });
            if better {
                best = Some((weight, pattern.len(), mime.to_owned()));
            }
        }
    }
    best.map(|(_, _, mime)| mime)
}

/// Whether `pattern`, with `*` and `?` wildcards, matches all of `name`.
/// A pattern with a bracket expression matches nothing.
fn glob_matches(pattern: &str, name: &str, case_sensitive: bool) -> bool {
    if pattern.contains('[') {
        return false;
    }
    let fold = |text: &str| -> Vec<char> {
        if case_sensitive {
            text.chars().collect()
        } else {
            text.chars().flat_map(char::to_lowercase).collect()
        }
    };
    wildcard(&fold(pattern), &fold(name))
}

/// Iterative wildcard match with one backtrack point, linear in practice.
fn wildcard(pattern: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(&wanted) if wanted == '?' || Some(&wanted) == text.get(t) => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((star_p, star_t)) => {
                    p = star_p + 1;
                    t = star_t + 1;
                    star = Some((star_p, star_t + 1));
                }
                None => return false,
            },
        }
    }
    pattern
        .get(p..)
        .is_some_and(|rest| rest.iter().all(|c| *c == '*'))
}

// ----- Desktop entries -----

/// One usable desktop entry.
#[derive(Clone, Debug)]
struct Entry {
    id: String,
    name: String,
    mime: Vec<String>,
    launch: Launch,
}

impl Entry {
    fn handler(&self, default: bool) -> Handler {
        Handler {
            id: self.id.clone(),
            name: self.name.clone(),
            program: self.launch.program.to_string_lossy().into_owned(),
            default,
            launch: self.launch.clone(),
        }
    }
}

/// Every desktop entry, the first of each identifier winning.
struct Entries {
    /// Usable entries, in the order they were found.
    valid: Vec<Entry>,
    /// Identifier to index in `valid`, or `None` for an identifier whose
    /// winning entry is hidden or unusable, which shadows later ones.
    by_id: HashMap<String, Option<usize>>,
}

impl Entries {
    fn load(dirs: &Dirs) -> Self {
        Self::load_within(dirs, MAX_ENTRY_FILES)
    }

    /// Scan every data folder's `applications`, reading at most `total`
    /// directory entries. Each folder's share is what is left divided by the
    /// folders left, so a folder that uses less passes the rest on, and one
    /// that would use more stops at its share.
    fn load_within(dirs: &Dirs, total: usize) -> Self {
        let mut entries = Self {
            valid: Vec::new(),
            by_id: HashMap::new(),
        };
        let mut left = total;
        for (index, folder) in dirs.data.iter().enumerate() {
            let share = left / (dirs.data.len() - index);
            let mut budget = share;
            let applications = folder.join("applications");
            entries.scan(dirs, &applications, &applications, 0, &mut budget);
            left -= share - budget;
        }
        entries
    }

    fn get(&self, id: &str) -> Option<&Entry> {
        self.by_id
            .get(id)
            .copied()
            .flatten()
            .and_then(|index| self.valid.get(index))
    }

    fn scan(&mut self, dirs: &Dirs, base: &Path, folder: &Path, depth: usize, budget: &mut usize) {
        let Ok(mut listing) = std::fs::read_dir(folder) else {
            return;
        };
        // Every entry read counts, whatever its kind, so a folder of many
        // other files cannot make the scan unbounded. The budget is checked
        // before each read, so none is read once it is spent. A folder with
        // more entries than its share is cut at the share, in the order the
        // file system lists them; what is read is then sorted.
        let mut paths: Vec<(PathBuf, bool)> = Vec::new();
        while *budget > 0 {
            let Some(item) = listing.next() else {
                break;
            };
            *budget -= 1;
            if let Ok(item) = item {
                // The entry's own type, not its target's: a link is never a
                // folder here, so the scan cannot leave the data folder.
                let is_folder = item.file_type().is_ok_and(|kind| kind.is_dir());
                paths.push((item.path(), is_folder));
            }
        }
        paths.sort();
        for (path, is_folder) in paths {
            if is_folder {
                if depth < MAX_ENTRY_DEPTH {
                    self.scan(dirs, base, &path, depth + 1, budget);
                }
                continue;
            }
            // A link to a desktop entry, as Flatpak exports, is still read:
            // `read_bounded` follows it and requires a regular file, so a
            // link to a folder is refused there.
            if path
                .extension()
                .is_none_or(|extension| extension != "desktop")
            {
                continue;
            }
            let Some(id) = desktop_id(base, &path) else {
                continue;
            };
            if self.by_id.contains_key(&id) {
                continue;
            }
            let entry = read_bounded(&path, MAX_ENTRY_BYTES)
                .and_then(|text| parse_entry(dirs, &id, &path, &text));
            let slot = entry.map(|entry| {
                self.valid.push(entry);
                self.valid.len() - 1
            });
            self.by_id.insert(id, slot);
        }
    }
}

/// The desktop file identifier: the path below `applications` with `/`
/// replaced by `-`.
fn desktop_id(base: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(base).ok()?;
    let parts: Option<Vec<&str>> = relative
        .components()
        .map(|component| component.as_os_str().to_str())
        .collect();
    Some(parts?.join("-"))
}

/// The keys of the `[Desktop Entry]` group, values unescaped.
fn entry_group(text: &str) -> HashMap<String, String> {
    let mut keys = HashMap::new();
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            inside = line.trim_end() == "[Desktop Entry]";
            continue;
        }
        if !inside {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            keys.entry(key.trim().to_owned())
                .or_insert_with(|| unescape(value.trim()));
        }
    }
    keys
}

/// Undo the string escapes `\s`, `\n`, `\t`, `\r`, and `\\`. Any other
/// backslash is kept, for the `Exec` quoting rules to read.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn is_true(keys: &HashMap<String, String>, key: &str) -> bool {
    keys.get(key).is_some_and(|value| value == "true")
}

fn list(keys: &HashMap<String, String>, key: &str) -> Vec<String> {
    keys.get(key)
        .map(|value| {
            value
                .split(';')
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn localized(keys: &HashMap<String, String>, key: &str, locale: Option<&str>) -> Option<String> {
    if let Some(locale) = locale {
        let language = locale.split('_').next().unwrap_or(locale);
        for variant in [locale, language] {
            if let Some(value) = keys.get(&format!("{key}[{variant}]")) {
                return Some(value.clone());
            }
        }
    }
    keys.get(key).cloned()
}

/// A usable application entry, or `None` for one that is hidden, not shown
/// here, runs in a terminal, cannot be parsed, or whose program is missing.
fn parse_entry(dirs: &Dirs, id: &str, path: &Path, text: &str) -> Option<Entry> {
    let keys = entry_group(text);
    if keys.get("Type").map(String::as_str) != Some("Application")
        || is_true(&keys, "Hidden")
        || is_true(&keys, "NoDisplay")
        || is_true(&keys, "Terminal")
    {
        return None;
    }
    let only = list(&keys, "OnlyShowIn");
    if !only.is_empty() && !only.iter().any(|name| dirs.desktops.contains(name)) {
        return None;
    }
    if list(&keys, "NotShowIn")
        .iter()
        .any(|name| dirs.desktops.contains(name))
    {
        return None;
    }
    if let Some(try_exec) = keys.get("TryExec") {
        resolve_program(dirs, try_exec)?;
    }
    let name = localized(&keys, "Name", dirs.locale.as_deref())?;
    let mut exec = split_exec(keys.get("Exec")?)?;
    if exec.is_empty() {
        return None;
    }
    let (program_name, _) = exec.remove(0);
    if program_name.contains('%') {
        return None;
    }
    let program = resolve_program(dirs, &program_name)?;
    if file_code_reaches_code(&program_name, &program, &exec) {
        return None;
    }
    let arguments: Vec<String> = exec.into_iter().map(|(text, _)| text).collect();
    let launch = Launch {
        program,
        arguments,
        icon: keys.get("Icon").filter(|icon| !icon.is_empty()).cloned(),
        name: name.clone(),
        entry_file: path.to_path_buf(),
        working_folder: keys
            .get("Path")
            .map(PathBuf::from)
            .filter(|folder| folder.is_absolute()),
    };
    // An entry whose field codes cannot be expanded is not offered.
    expand(&launch, Path::new("/"))?;
    Some(Entry {
        id: id.to_owned(),
        name,
        mime: list(&keys, "MimeType"),
        launch,
    })
}

/// Split an `Exec` value into arguments under the specification's quoting
/// rules: an argument in double quotes may hold spaces, and inside it a
/// backslash escapes `"`, `` ` ``, `$`, and `\`. `None` for an unterminated
/// quote. Each argument comes with whether any part of it was quoted.
fn split_exec(value: &str) -> Option<Vec<(String, bool)>> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut in_argument = false;
    let mut quoted = false;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' => {
                if in_argument {
                    arguments.push((std::mem::take(&mut current), quoted));
                    in_argument = false;
                    quoted = false;
                }
            }
            '"' => {
                in_argument = true;
                quoted = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => {
                            let next = chars.next()?;
                            if !matches!(next, '"' | '`' | '$' | '\\') {
                                current.push('\\');
                            }
                            current.push(next);
                        }
                        other => current.push(other),
                    }
                }
            }
            other => {
                in_argument = true;
                current.push(other);
            }
        }
    }
    if in_argument {
        arguments.push((current, quoted));
    }
    Some(arguments)
}

/// Whether a file field code (`%f`, `%F`, `%u`, `%U`) would put the file's
/// name where a program reads code or a command line (ADR-0159). Two shapes:
/// the code is inside an argument that was quoted in the entry, where the
/// specification leaves field codes undefined and a wrapper such as
/// `sh -c "editor %f"` splices the raw path into a script; or the program, or
/// an argument before the code, is a shell, an interpreter, or a launcher
/// such as `env`, which reads an argument as code (`sh -c editor%f`).
/// A name may hold `$(...)`, `;`, or backquotes, so neither entry is offered.
fn file_code_reaches_code(
    program_name: &str,
    program: &Path,
    arguments: &[(String, bool)],
) -> bool {
    let mut interpreter = is_interpreter(program_name)
        || program
            .file_name()
            .is_some_and(|name| is_interpreter(&name.to_string_lossy()))
        || fs::canonicalize(program).is_ok_and(|real| {
            real.file_name()
                .is_some_and(|name| is_interpreter(&name.to_string_lossy()))
        });
    for (text, quoted) in arguments {
        if has_file_code(text) && (*quoted || interpreter) {
            return true;
        }
        interpreter = interpreter || is_interpreter(text);
    }
    false
}

/// Whether `text` holds `%f`, `%F`, `%u`, or `%U`; `%%` is a literal percent.
fn has_file_code(text: &str) -> bool {
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '%' && matches!(chars.next(), Some('f' | 'F' | 'u' | 'U')) {
            return true;
        }
    }
    false
}

/// Whether a program name, by its last path component, is a shell, a script
/// interpreter, or a launcher that runs another program from its arguments.
fn is_interpreter(name: &str) -> bool {
    const EXACT: &[&str] = &[
        "sh", "bash", "dash", "zsh", "ksh", "mksh", "ash", "csh", "tcsh", "fish", "busybox", "env",
        "node", "nodejs", "deno", "bun", "lua", "luajit", "php", "pwsh", "xargs", "nohup",
        "setsid", "nice", "timeout", "script", "eval", "exec", "command", "flock", "stdbuf",
    ];
    const PREFIX: &[&str] = &["python", "perl", "ruby", "pypy", "tclsh", "wish", "guile"];
    let base = name.rsplit('/').next().unwrap_or(name);
    EXACT.contains(&base) || PREFIX.iter().any(|prefix| base.starts_with(prefix))
}

/// The arguments after the program, with field codes expanded for `file`.
///
/// `%f` and `%F` become the file's path, and `%u` and `%U` its `file:` URI;
/// `%F` and `%U` only as a whole argument. `%i` becomes `--icon` and the
/// icon, or nothing; `%c` the name; `%k` the entry file; `%%` a percent
/// sign; the deprecated codes nothing, and an argument of nothing else is
/// dropped. An argument that was empty in the entry, such as `""`, stays an
/// empty argument. When no file code appears, the path is added at the end.
/// `None` for any other code.
fn expand(launch: &Launch, file: &Path) -> Option<Vec<OsString>> {
    let mut out: Vec<OsString> = Vec::new();
    let mut used_file = false;
    for argument in &launch.arguments {
        match argument.as_str() {
            "%f" | "%F" => {
                out.push(file.as_os_str().to_owned());
                used_file = true;
                continue;
            }
            "%u" | "%U" => {
                out.push(file_uri(file));
                used_file = true;
                continue;
            }
            "%i" => {
                if let Some(icon) = &launch.icon {
                    out.push(OsString::from("--icon"));
                    out.push(OsString::from(icon));
                }
                continue;
            }
            _ => {}
        }
        let mut expanded = OsString::new();
        let mut dropped_code = false;
        let mut chars = argument.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                expanded.push(c.encode_utf8(&mut [0; 4]));
                continue;
            }
            match chars.next()? {
                'f' => {
                    expanded.push(file.as_os_str());
                    used_file = true;
                }
                'u' => {
                    expanded.push(file_uri(file));
                    used_file = true;
                }
                'c' => expanded.push(&launch.name),
                'k' => expanded.push(launch.entry_file.as_os_str()),
                '%' => expanded.push("%"),
                'd' | 'D' | 'n' | 'N' | 'v' | 'm' => dropped_code = true,
                _ => return None,
            }
        }
        // Only an argument that held nothing but deprecated codes is dropped.
        if !expanded.is_empty() || !dropped_code {
            out.push(expanded);
        }
    }
    if !used_file {
        out.push(file.as_os_str().to_owned());
    }
    Some(out)
}

/// `file` as a `file:` URI: its bytes, with every byte other than an
/// unreserved character or `/` percent-encoded, so a name that is not UTF-8
/// is still exact.
fn file_uri(file: &Path) -> OsString {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut uri = String::from("file://");
    for &byte in file.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            uri.push(char::from(byte));
        } else {
            uri.push('%');
            uri.push(char::from(HEX[usize::from(byte >> 4)]));
            uri.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
    }
    OsString::from(uri)
}

/// The absolute path of an executable regular file: `name` itself when it is
/// absolute, otherwise the first match in `$PATH`. A relative name with a
/// separator is refused.
fn resolve_program(dirs: &Dirs, name: &str) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.is_absolute() {
        return is_executable(candidate).then(|| candidate.to_path_buf());
    }
    if name.is_empty() || name.contains('/') {
        return None;
    }
    dirs.path
        .iter()
        .map(|folder| folder.join(name))
        .find(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

// ----- mimeapps.list -----

/// What the `mimeapps.list` files say about the file's types.
#[derive(Debug, Default)]
struct Associations {
    /// The first usable default for the most specific type that has one.
    default: Option<String>,
    /// Added associations, in precedence order.
    added: Vec<String>,
    /// `(type, identifier)` pairs that a file removed.
    removed: HashSet<(String, String)>,
}

impl Associations {
    fn load(dirs: &Dirs, types: &[String], entries: &Entries) -> Self {
        let files: Vec<HashMap<String, HashMap<String, Vec<String>>>> = list_files(dirs)
            .iter()
            .filter_map(|path| read_bounded(path, MAX_LIST_BYTES))
            .map(|text| groups(&text))
            .collect();
        let mut associations = Self::default();
        for mime in types {
            // Removals apply only to files of lower precedence.
            let mut removed_here: HashSet<String> = HashSet::new();
            for file in &files {
                let ids = |group: &str| {
                    file.get(group)
                        .and_then(|group| group.get(mime))
                        .cloned()
                        .unwrap_or_default()
                };
                if associations.default.is_none() {
                    associations.default = ids("Default Applications")
                        .into_iter()
                        .find(|id| !removed_here.contains(id) && entries.get(id).is_some());
                }
                for id in ids("Added Associations") {
                    if !removed_here.contains(&id) && !associations.added.contains(&id) {
                        associations.added.push(id);
                    }
                }
                removed_here.extend(ids("Removed Associations"));
            }
            for id in removed_here {
                associations.removed.insert((mime.clone(), id));
            }
        }
        associations
    }
}

/// The `mimeapps.list` files, highest precedence first.
fn list_files(dirs: &Dirs) -> Vec<PathBuf> {
    let desktops: Vec<String> = dirs
        .desktops
        .iter()
        .map(|desktop| desktop.to_lowercase())
        .collect();
    let mut files = Vec::new();
    let folders = dirs
        .config
        .iter()
        .cloned()
        .chain(dirs.data.iter().map(|folder| folder.join("applications")));
    for folder in folders {
        for desktop in &desktops {
            files.push(folder.join(format!("{desktop}-mimeapps.list")));
        }
        files.push(folder.join("mimeapps.list"));
    }
    files
}

/// Group name to key to semicolon list.
fn groups(text: &str) -> HashMap<String, HashMap<String, Vec<String>>> {
    let mut groups: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            current = Some(name.to_owned());
            continue;
        }
        let (Some(group), Some((key, value))) = (&current, line.split_once('=')) else {
            continue;
        };
        let ids = value
            .split(';')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect();
        groups
            .entry(group.clone())
            .or_default()
            .entry(key.trim().to_owned())
            .or_insert(ids);
    }
    groups
}

// ----- Reading -----

/// The whole file as UTF-8 if it is a regular file of at most `max` bytes.
/// Links are followed: these folders are the operator's and the system's,
/// and Flatpak exports its entries as links. The open does not block, so a
/// FIFO with no writer is refused by the type check instead of hanging.
fn read_bounded(path: &Path, max: u64) -> Option<String> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > max {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max.checked_add(1)?)
        .read_to_end(&mut bytes)
        .ok()?;
    if u64::try_from(bytes.len()).ok()? > max {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests;
