# 0159: Refuse desktop entries that put the file path into shell code

- Status: Accepted
- Date: 2026-12-15
- Amends: [ADR-0155](0155-view-a-workspace-file-and-open-it-with-an-installed-application.md)

## Context

ADR-0155 starts an installed application directly, never through a shell, with
the file's path as one argument. The path replaced `%f` and `%F` anywhere in
an argument. An installed entry such as `Exec=sh -c "editor %f"` therefore
became `["sh", "-c", "editor <path>"]`, and the shell read the path as code. A
workspace file name may hold `$(...)`, `;`, and backquotes (the broker allows
them), so a name such as `a$(touch x).txt` ran code as the operator, outside
the sandbox, when the operator confirmed that application. The confirmation
names the program (`sh`) and the path, but a path in a script is not
recognisably code. The Desktop Entry Specification leaves field codes inside
quoted arguments undefined.

## Decision

1. The entry parser keeps whether each `Exec` argument came from a quoted
   token.
2. An entry is not offered when `%f`, `%F`, `%u`, or `%U` appears in a quoted
   argument.
3. An entry is not offered when a file code appears in an argument at or
   after a shell, script interpreter, or launcher that runs another program
   from its arguments: the program itself or an earlier argument, by last path
   component, is `sh`, `bash`, `dash`, `zsh`, `ksh`, `fish`, `env`, `busybox`,
   `node`, `deno`, `php`, `xargs`, `nohup`, `timeout`, `nice`, `python*`,
   `perl*`, `ruby*`, or a similar name in the list in `open_with/xdg.rs`. The
   resolved program's real file name counts too, so a symlink named `editor`
   to `bash` is caught.
4. Unquoted codes, alone or inside a larger argument (`editor %f`,
   `editor --file=%f`, `"/opt/My App/app" %U`), expand as before: the program
   is started without a shell, so the path stays one argument.
5. `%u` and `%U` are percent-encoded to unreserved characters and `/`, so they
   cannot carry shell syntax, but a quoted or interpreter `%u` is refused for
   the same reason, so that rule does not depend on the encoding.

## Alternatives considered

- **Quote check only.** `sh -c editor%f` and `sh -c %f` (the path as the
  script) have no quotes and still run code.
- **Refuse every embedded code.** It would break conforming entries such as
  `--file=%f`, which ADR-0155 supports.
- **Escape the path for a shell.** The entry's script language is unknown and
  a wrong escape is a new injection.
- **Offer the entry with a warning.** The operator cannot judge a file name's
  effect in a script at confirmation time.

## Consequences

- Some applications that wrap a launcher script (`sh -c "app %f"`) are no
  longer offered. The operator opens such a file through a different
  application or the terminal.
- The interpreter rule also refuses entries that would be safe, because it
  cannot tell code from data in an interpreter's arguments:
  `python3 /usr/share/app/app.py %F` and `env VAR=1 app %f`, where the path is
  only an argument, and `sh -c 'app "$1"' sh %f`, which passes it as a
  positional parameter. Narrowing the rule to code-taking flags such as `-c`
  and `-e`, and following `env` to the program it starts, would bring those
  back, but each interpreter's flags would have to be modelled. That is left
  for a later change, if an application the operator needs is missing from
  the list.
- The interpreter list is a deny list. A script or launcher with another name
  that passes the path to a shell is not caught; the confirmation still names
  the program and path.
- Tested on Linux only with fixture entries; no real installed application was
  checked.

## References

- [ADR-0155](0155-view-a-workspace-file-and-open-it-with-an-installed-application.md)
- [Desktop Entry Specification](https://specifications.freedesktop.org/desktop-entry-spec/latest/)
