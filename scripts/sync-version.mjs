import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const files = [
  "Cargo.toml",
  "Cargo.lock",
  "src-tauri/Cargo.toml",
  "src-tauri/tauri.conf.json",
  "package.json",
  "package-lock.json",
];
const versionPattern = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/;

function validateVersion(version) {
  const match = versionPattern.exec(version);
  if (!match || match[4]?.split(".").some(part => /^\d+$/.test(part) && part.length > 1 && part.startsWith("0"))) {
    throw new Error("Version must be a valid release or prerelease version, e.g. 2.1.0 or 2.1.0-rc.1");
  }
}

function manifestVersion(content, expectedName) {
  const section = /^\[package\][^\S\r\n]*\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(content);
  if (!section) throw new Error(`Missing [package] in ${expectedName} manifest`);
  const names = [...section[1].matchAll(/^name\s*=\s*"([^"]+)"\s*$/gm)];
  const versions = [...section[1].matchAll(/^version\s*=\s*"([^"]+)"\s*$/gm)];
  if (names.length !== 1 || names[0][1] !== expectedName || versions.length !== 1) {
    throw new Error(`Expected one name and version for ${expectedName}`);
  }
  return versions[0][1];
}

function replaceManifestVersion(content, expectedName, version) {
  manifestVersion(content, expectedName);
  return content.replace(/^(\[package\][^\S\r\n]*\r?\n)([\s\S]*?)(?=^\[|(?![\s\S]))/m, (_, heading, section) =>
    heading + section.replace(/^(version\s*=\s*")[^"]+(")/m, (_, prefix, suffix) => `${prefix}${version}${suffix}`));
}

function lockPackages(content) {
  const packages = new Map();
  for (const section of content.split(/^\[\[package\]\]\s*$/m).slice(1)) {
    const name = /^name\s*=\s*"([^"]+)"\s*$/m.exec(section)?.[1];
    const version = /^version\s*=\s*"([^"]+)"\s*$/m.exec(section)?.[1];
    if (!name || !version) throw new Error("Invalid Cargo.lock package entry");
    const entries = packages.get(name) ?? [];
    entries.push(version);
    packages.set(name, entries);
  }
  return packages;
}

function localLockVersion(content, name) {
  const versions = lockPackages(content).get(name);
  if (!versions || versions.length !== 1) throw new Error(`Expected one ${name} entry in Cargo.lock`);
  return versions[0];
}

function readFiles() {
  return new Map(files.map(file => [file, readFileSync(join(root, file), "utf8")]));
}

function versions(contents) {
  const packageJson = JSON.parse(contents.get("package.json"));
  const npmLock = JSON.parse(contents.get("package-lock.json"));
  const tauri = JSON.parse(contents.get("src-tauri/tauri.conf.json"));
  if (packageJson.name !== "dicom-grep-desktop" || npmLock.name !== packageJson.name ||
      npmLock.packages?.[""]?.name !== packageJson.name) {
    throw new Error("Unexpected npm package or lockfile structure");
  }
  return new Map([
    ["Cargo.toml", manifestVersion(contents.get("Cargo.toml"), "dicom-grep-core")],
    ["Cargo.lock (core)", localLockVersion(contents.get("Cargo.lock"), "dicom-grep-core")],
    ["Cargo.lock (gui)", localLockVersion(contents.get("Cargo.lock"), "dicom-grep-gui")],
    ["src-tauri/Cargo.toml", manifestVersion(contents.get("src-tauri/Cargo.toml"), "dicom-grep-gui")],
    ["src-tauri/tauri.conf.json", tauri.version],
    ["package.json", packageJson.version],
    ["package-lock.json", npmLock.version],
    ["package-lock.json (root)", npmLock.packages[""].version],
  ]);
}

function checkVersions(contents, expected) {
  const values = versions(contents);
  const target = expected ?? values.get("Cargo.toml");
  if (typeof target !== "string") throw new Error("Missing project version");
  validateVersion(target);
  const mismatches = [...values].filter(([, value]) => value !== target);
  if (mismatches.length) {
    throw new Error(`Version mismatch (expected ${target}): ${mismatches.map(([file, value]) => `${file}: ${value}`).join(", ")}`);
  }
  return target;
}

function nonProjectPackages(content) {
  return content.split(/^\[\[package\]\]\s*$/m).slice(1)
    .filter(section => !/^name\s*=\s*"dicom-grep-(?:core|gui)"\s*$/m.test(section))
    .map(section => section.trim())
    .sort()
    .join("\n");
}

function npmDependencies(content) {
  const lock = JSON.parse(content);
  delete lock.version;
  delete lock.packages[""].version;
  return JSON.stringify(lock);
}

function npmPackageContents(content) {
  const packageJson = JSON.parse(content);
  delete packageJson.version;
  return JSON.stringify(packageJson);
}

function replaceTauriVersion(content, version) {
  const parsed = JSON.parse(content);
  if (typeof parsed.version !== "string") throw new Error("Missing Tauri version");
  const matches = [...content.matchAll(/^(\s*"version"\s*:\s*")[^"]+(")/gm)];
  if (matches.length !== 1) throw new Error("Expected one Tauri version field");
  return content.replace(/^(\s*"version"\s*:\s*")[^"]+(")/m, (_, prefix, suffix) => `${prefix}${version}${suffix}`);
}

function run(command, args) {
  execFileSync(command, args, { cwd: root, stdio: "inherit" });
}

function syncVersion(version) {
  validateVersion(version);
  const before = readFiles();
  versions(before);
  const npm = process.env.npm_execpath;
  if (!npm) throw new Error("Run this command using npm run version:sync");
  const coreManifest = replaceManifestVersion(before.get("Cargo.toml"), "dicom-grep-core", version);
  const guiManifest = replaceManifestVersion(before.get("src-tauri/Cargo.toml"), "dicom-grep-gui", version);
  const tauriConfig = replaceTauriVersion(before.get("src-tauri/tauri.conf.json"), version);

  try {
    writeFileSync(join(root, "Cargo.toml"), coreManifest);
    writeFileSync(join(root, "src-tauri/Cargo.toml"), guiManifest);
    writeFileSync(join(root, "src-tauri/tauri.conf.json"), tauriConfig);
    run(process.execPath, [npm, "version", version, "--no-git-tag-version", "--ignore-scripts", "--allow-same-version"]);
    run("cargo", ["update", "--workspace", "--offline"]);
    const after = readFiles();
    checkVersions(after, version);
    if (nonProjectPackages(before.get("Cargo.lock")) !== nonProjectPackages(after.get("Cargo.lock"))) {
      throw new Error("Third-party package versions changed in Cargo.lock");
    }
    if (npmDependencies(before.get("package-lock.json")) !== npmDependencies(after.get("package-lock.json"))) {
      throw new Error("npm lockfile dependencies changed");
    }
    if (npmPackageContents(before.get("package.json")) !== npmPackageContents(after.get("package.json"))) {
      throw new Error("npm package fields changed unexpectedly");
    }
    console.log(`Project version synchronized: ${version}`);
  } catch (error) {
    const restoreErrors = [];
    for (const [file, content] of before) {
      try { writeFileSync(join(root, file), content); }
      catch (restoreError) { restoreErrors.push(`${file}: ${restoreError.message}`); }
    }
    if (restoreErrors.length) throw new Error(`${error.message}; failed to restore: ${restoreErrors.join(", ")}`);
    throw error;
  }
}

try {
  const args = process.argv.slice(2);
  if (args.length === 1 && args[0] === "--check") {
    console.log(`Project versions match: ${checkVersions(readFiles())}`);
  } else if (args.length === 1) {
    syncVersion(args[0]);
  } else {
    throw new Error("Usage: npm run version:sync -- <version> or npm run version:check");
  }
} catch (error) {
  console.error(`Version synchronization failed: ${error.message}`);
  process.exitCode = 1;
}
