import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const sourceRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const tracked = ["Cargo.toml", "Cargo.lock", "src-tauri/Cargo.toml",
  "src-tauri/tauri.conf.json", "package.json", "package-lock.json"];

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "dicom-grep-version-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const dir of ["scripts", "src", "src-tauri/src", "helper/src"]) {
    mkdirSync(join(root, dir), { recursive: true });
  }
  copyFileSync(join(sourceRoot, "scripts/sync-version.mjs"), join(root, "scripts/sync-version.mjs"));
  writeFileSync(join(root, "Cargo.toml"), '[package]\nname = "dicom-grep-core"\nversion = "1.2.3"\nedition = "2021"\n\n[workspace]\nmembers = ["src-tauri"]\nresolver = "2"\n\n[dependencies]\nhelper = { path = "helper" }\n');
  writeFileSync(join(root, "src/lib.rs"), "");
  writeFileSync(join(root, "helper/Cargo.toml"), '[package]\nname = "helper"\nversion = "0.4.0"\nedition = "2021"\n');
  writeFileSync(join(root, "helper/src/lib.rs"), "");
  writeFileSync(join(root, "src-tauri/Cargo.toml"), '[package]\nname = "dicom-grep-gui"\nversion = "1.2.3"\nedition = "2021"\n\n[dependencies]\ndicom-grep-core = { path = ".." }\n');
  writeFileSync(join(root, "src-tauri/src/main.rs"), "fn main() {}\n");
  writeFileSync(join(root, "src-tauri/tauri.conf.json"), '{\n  "version": "1.2.3"\n}\n');
  writeFileSync(join(root, "package.json"), '{\n  "name": "dicom-grep-desktop",\n  "version": "1.2.3",\n  "private": true\n}\n');
  writeFileSync(join(root, "package-lock.json"), '{\n  "name": "dicom-grep-desktop",\n  "version": "1.2.3",\n  "lockfileVersion": 3,\n  "requires": true,\n  "packages": {\n    "": {\n      "name": "dicom-grep-desktop",\n      "version": "1.2.3"\n    }\n  }\n}\n');
  execFileSync("cargo", ["generate-lockfile", "--offline"], { cwd: root });
  return root;
}

function run(root, arg, env = process.env) {
  return spawnSync(process.execPath, [join(root, "scripts/sync-version.mjs"), arg], {
    cwd: root, env, encoding: "utf8",
  });
}

function snapshot(root) {
  return tracked.map(file => readFileSync(join(root, file), "utf8"));
}

test("synchronizes releases and prereleases with npm and Cargo without changing dependencies", t => {
  const root = fixture(t);
  for (const version of ["2.0.0", "2.1.0-rc.1", "2.1.0-rc.1"]) {
    const result = run(root, version);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(run(root, "--check").status, 0);
    const contents = snapshot(root);
    assert.ok(contents.every(content => content.includes(version)));
    assert.match(contents[1], /name = "helper"\r?\nversion = "0\.4\.0"/);
    for (const manifest of ["Cargo.toml", "src-tauri/Cargo.toml"]) {
      execFileSync("cargo", ["metadata", "--offline", "--locked", "--format-version", "1", "--manifest-path", manifest], { cwd: root });
    }
  }
});

test("rejects invalid versions without modifying files", t => {
  const root = fixture(t);
  const before = snapshot(root);
  for (const version of ["1.02.3", "2.0.0-01", "2.0", "2.0.0+build", "2.0.0;echo"]) {
    const result = run(root, version);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /valid release or prerelease/);
    assert.deepEqual(snapshot(root), before);
  }
});

test("check reports inconsistent versions without modifying files", t => {
  const root = fixture(t);
  const cases = [
    ["Cargo.toml", 'name = "dicom-grep-core"\nversion = "1.2.3"', 'name = "dicom-grep-core"\nversion = "1.2.4"'],
    ["Cargo.lock", 'name = "dicom-grep-core"\nversion = "1.2.3"', 'name = "dicom-grep-core"\nversion = "1.2.4"'],
    ["src-tauri/Cargo.toml", 'name = "dicom-grep-gui"\nversion = "1.2.3"', 'name = "dicom-grep-gui"\nversion = "1.2.4"'],
    ["Cargo.lock", 'name = "dicom-grep-gui"\nversion = "1.2.3"', 'name = "dicom-grep-gui"\nversion = "1.2.4"'],
    ["src-tauri/tauri.conf.json", '"version": "1.2.3"', '"version": "1.2.4"'],
    ["package.json", '"version": "1.2.3"', '"version": "1.2.4"'],
    ["package-lock.json", '  "version": "1.2.3"', '  "version": "1.2.4"'],
    ["package-lock.json", '      "version": "1.2.3"', '      "version": "1.2.4"'],
  ];
  for (const [file, original, changed] of cases) {
    const path = join(root, file);
    const contents = readFileSync(path, "utf8");
    assert.ok(contents.includes(original), file);
    writeFileSync(path, contents.replace(original, changed));
    const before = snapshot(root);
    const result = run(root, "--check");
    assert.notEqual(result.status, 0, file);
    assert.match(result.stderr, /Version mismatch/);
    assert.deepEqual(snapshot(root), before);
    writeFileSync(path, contents);
  }
});

test("synchronization repairs inconsistent project versions and preserves other edits", t => {
  const root = fixture(t);
  const manifest = join(root, "Cargo.toml");
  writeFileSync(manifest, readFileSync(manifest, "utf8") + "\n# Existing local change\n");
  writeFileSync(join(root, "src-tauri/tauri.conf.json"), '{\n  "version": "1.2.4"\n}\n');
  const result = run(root, "1.2.3");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(run(root, "--check").status, 0);
  assert.match(readFileSync(manifest, "utf8"), /# Existing local change/);
});

test("rejects unexpected lockfile structure before writing", t => {
  const root = fixture(t);
  const lock = join(root, "Cargo.lock");
  writeFileSync(lock, readFileSync(lock, "utf8").replace('name = "dicom-grep-core"', 'name = "other"'));
  const before = snapshot(root);
  const result = run(root, "2.0.0");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Expected one dicom-grep-core entry/);
  assert.deepEqual(snapshot(root), before);
});

test("restores existing file contents if Cargo cannot run", t => {
  const root = fixture(t);
  const before = snapshot(root);
  const result = run(root, "2.0.0", { ...process.env, PATH: "" });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /cargo/i);
  assert.deepEqual(snapshot(root), before);
});
