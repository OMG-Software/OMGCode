/**
 * The package's `module` field names a file the package does not ship, so the real ES module is
 * imported by path. Its types are the package's own.
 */
declare module "@xterm/headless/lib-headless/xterm-headless.mjs" {
  export * from "@xterm/headless";
}
