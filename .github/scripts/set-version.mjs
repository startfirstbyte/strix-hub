#!/usr/bin/env node
// A synchronized version is released into the project manifest files.
// It is used by: node .github/scripts/set-version.mjs <version> [--root <dir>]

import fs from "node:fs";
import path from "node:path";

const SEMVER_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?$/;

function parseArgs(argv) {
  let rawVersion = null;
  let rootDir = process.cwd();

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--root") {
      const next = argv[i + 1];
      if (!next) {
        throw new Error("Thiếu giá trị cho tham số --root");
      }
      rootDir = path.resolve(next);
      i += 1;
    } else if (arg.startsWith("--root=")) {
      rootDir = path.resolve(arg.slice("--root=".length));
    } else if (arg.startsWith("-")) {
      throw new Error(`Tham số không hợp lệ: ${arg}`);
    } else if (rawVersion === null) {
      rawVersion = arg;
    } else {
      throw new Error(`Tham số thừa: ${arg}`);
    }
  }

  if (!rawVersion) {
    throw new Error("Thiếu phiên bản. Cách dùng: set-version.mjs <version> [--root <dir>]");
  }

  const version = rawVersion.startsWith("v") ? rawVersion.slice(1) : rawVersion;
  if (!SEMVER_RE.test(version)) {
    throw new Error(
      `Phiên bản không hợp lệ "${rawVersion}". Yêu cầu chuẩn semver X.Y.Z hoặc X.Y.Z-prerelease.`
    );
  }

  return { version, rootDir };
}

function updateJsonVersion(filePath, version) {
  const raw = fs.readFileSync(filePath, "utf8");
  const data = JSON.parse(raw);
  data.version = version;
  fs.writeFileSync(filePath, `${JSON.stringify(data, null, 2)}\n`, "utf8");
}

function updateCargoPackageVersion(filePath, version) {
  const raw = fs.readFileSync(filePath, "utf8");
  const eol = raw.includes("\r\n") ? "\r\n" : "\n";
  const lines = raw.split(eol);

  let inPackage = false;
  let updated = false;

  for (let i = 0; i < lines.length; i += 1) {
    const trimmed = lines[i].trim();
    if (trimmed.startsWith("[") && !trimmed.startsWith("[[")) {
      if (inPackage && !updated) {
        break;
      }
      inPackage = trimmed === "[package]";
      continue;
    }

    if (inPackage && /^version\s*=\s*"[^"]*"/.test(trimmed)) {
      lines[i] = lines[i].replace(/^(version\s*=\s*)"[^"]*"/, `$1"${version}"`);
      updated = true;
      break;
    }
  }

  if (!updated) {
    throw new Error(`Không tìm thấy dòng version trong [package] tại ${filePath}`);
  }

  fs.writeFileSync(filePath, lines.join(eol), "utf8");
}

function main() {
  const { version, rootDir } = parseArgs(process.argv.slice(2));

  const jsonFiles = ["package.json", path.join("src-tauri", "tauri.conf.json")];
  for (const rel of jsonFiles) {
    updateJsonVersion(path.join(rootDir, rel), version);
  }

  const cargoFiles = [
    path.join("src-tauri", "Cargo.toml"),
    path.join("crates", "hub", "Cargo.toml"),
  ];
  for (const rel of cargoFiles) {
    updateCargoPackageVersion(path.join(rootDir, rel), version);
  }

  console.log(`Đã cập nhật phiên bản thành ${version} trong ${rootDir}`);
}

try {
  main();
} catch (err) {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(1);
}
