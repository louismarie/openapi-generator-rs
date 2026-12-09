#!/usr/bin/env node
"use strict";

const { spawnSync } = require("child_process");
const fs = require("fs");
const path = require("path");

const EXE = process.platform === "win32" ? "openapi-generator-rs.exe" : "openapi-generator-rs";

function resolveBinary() {
  if (process.env.OPENAPI_GENERATOR_RS_BIN && fs.existsSync(process.env.OPENAPI_GENERATOR_RS_BIN)) {
    return process.env.OPENAPI_GENERATOR_RS_BIN;
  }

  const candidates = [
    path.join(__dirname, "..", "vendor", `${process.platform}-${process.arch}`, EXE),
    path.join(__dirname, "..", "..", "target", "release", EXE),
    path.join(__dirname, "..", "..", "target", "debug", EXE),
  ];
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }

  return EXE;
}

const args = process.argv.slice(2);
const bin = resolveBinary();

if (args.length === 1 && args[0] === "--check-binary") {
  const probe = spawnSync(bin, ["version"], { encoding: "utf8" });
  if (probe.status === 0) {
    process.exit(0);
  }
  console.warn(
    "[openapi-generator-rs] Prebuilt binary not found on PATH. Install with `cargo install --path crates/openapi_generator-cli` or download a GitHub Release binary."
  );
  process.exit(0);
}

const result = spawnSync(bin, args, { stdio: "inherit" });
if (result.error) {
  console.error(
    `Failed to invoke ${bin}: ${result.error.message}\n` +
      "Install `openapi-generator-rs` via Cargo, Homebrew, or set OPENAPI_GENERATOR_RS_BIN."
  );
  process.exit(1);
}
process.exit(result.status === null ? 1 : result.status);
