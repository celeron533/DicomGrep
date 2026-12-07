import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { downloadXml, generateDictionaries, parseDictionary, updateIfChanged } from "../scripts/update-dictionaries.mjs";

const script = resolve(dirname(fileURLToPath(import.meta.url)), "../scripts/update-dictionaries.mjs");
const xml = `<?xml version="1.0"?>
<book xmlns="http://docbook.org/ns/docbook">
  <subtitle>DICOM PS3.6 2026d - Data Dictionary</subtitle>
  <table xml:id="table_6-1"><tbody>
    <tr><td>(0020,31xx)</td><td>Source <emphasis>Image</emphasis> &amp; &quot;IDs&quot;</td><td>Source&#x200B;IDs</td><td>CS</td><td>1-n</td><td>RET</td></tr>
    <tr><td>(0010,0010)</td><td>Patient Name</td><td>PatientName</td><td>PN</td><td>1</td><td></td></tr>
  </tbody></table>
  <table xml:id="table_7-1"><tbody><tr><td>(0002,0001)</td><td>Meta</td><td>Meta</td><td>OB</td><td>1</td><td></td></tr></tbody></table>
  <table xml:id="table_8-1"><tbody><tr><td>(0004,0001)</td><td>Directory</td><td>Directory</td><td>CS</td><td>1</td><td></td></tr></tbody></table>
  <table xml:id="table_A-1"><tbody>
    <tr><td>1.2.4</td><td>Example (Retired)</td><td>Old</td><td>SOP Class</td><td></td></tr>
    <tr><td>1.2.3</td><td>Example</td><td>Example</td><td>SOP Class</td><td></td></tr>
  </tbody></table>
</book>`;

async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), "dicom-grep-dictionary-test-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const sourcePath = join(root, "part06.xml");
  await writeFile(sourcePath, xml);
  return { root, sourcePath, outputDirectory: join(root, "output") };
}

async function snapshot(outputDirectory) {
  return Promise.all(["tags.csv", "uids.csv", "metadata.json"].map(name => readFile(join(outputDirectory, name))));
}

test("generates PowerShell-compatible CSV and metadata from namespaced XML", async t => {
  const options = await fixture(t);
  const result = await generateDictionaries(options);
  assert.deepEqual(result, { edition: "2026d", tags: 4, uids: 2 });
  const [tags, uids, metadataBytes] = await snapshot(options.outputDirectory);
  assert.equal(tags.toString(), [
    '"Tag","Name","Keyword","VR","VM","IsRetired"',
    '"(0002,0001)","Meta","Meta","OB","1","false"',
    '"(0004,0001)","Directory","Directory","CS","1","false"',
    '"(0010,0010)","Patient Name","PatientName","PN","1","false"',
    '"(0020,31xx)","Source Image & ""IDs""","SourceIDs","CS","1-n","true"',
    "",
  ].join("\r\n"));
  assert.equal(uids.toString(), [
    '"UID","Name","Keyword","Type","IsRetired"',
    '"1.2.3","Example","Example","SOP Class","false"',
    '"1.2.4","Example (Retired)","Old","SOP Class","true"',
    "",
  ].join("\r\n"));
  const metadata = JSON.parse(metadataBytes.toString());
  assert.equal(metadata.dicom_version, "2026d");
  assert.equal(metadata.source, "local XML");
  assert.match(metadata.generated_at_utc, /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/);
  assert.ok(Math.abs(Date.now() - Date.parse(metadata.generated_at_utc)) < 60_000);
});

test("rejects malformed, incomplete or empty dictionaries before writing", async t => {
  const options = await fixture(t);
  const invalidCases = [
    [xml.replace("2026d", "unknown"), /Missing or invalid DICOM PS3\.6 edition/],
    [xml.replace("table_A-1", "missing"), /Missing standard table: table_A-1/],
    [xml.replace("<td>PatientName</td>", ""), /Unexpected columns in table_6-1/],
    [xml.replace(/<table xml:id="table_A-1">[\s\S]*?<\/table>/, '<table xml:id="table_A-1"><tbody/></table>'), /Dictionary tables must not be empty/],
    [xml.replace("</book>", ""), /Invalid XML|unclosed/i],
    [xml.replace("&amp;", "&unknown;"), /Invalid XML/i],
  ];
  for (const [invalid, expected] of invalidCases) {
    await writeFile(options.sourcePath, invalid);
    await assert.rejects(generateDictionaries(options), expected);
    await assert.rejects(readFile(join(options.outputDirectory, "tags.csv")), { code: "ENOENT" });
  }
});

test("download errors are explicit and downloaded metadata records the official source", async t => {
  const { outputDirectory } = await fixture(t);
  await assert.rejects(downloadXml(async () => ({ ok: false, status: 503 })), /HTTP 503/);
  await assert.rejects(generateDictionaries({ outputDirectory, fetchImpl: async () => { throw new Error("offline"); } }), /offline/);
  await assert.rejects(readFile(join(outputDirectory, "metadata.json")), { code: "ENOENT" });
  await generateDictionaries({ outputDirectory, fetchImpl: async () => ({ ok: true, text: async () => xml }) });
  const metadata = JSON.parse(await readFile(join(outputDirectory, "metadata.json"), "utf8"));
  assert.equal(metadata.source, "https://dicom.nema.org/medical/dicom/current/source/docbook/part06/part06.xml");
});

test("only replaces existing output when CSV bytes or edition change", async t => {
  const options = await fixture(t);
  await generateDictionaries(options);
  const metadataPath = join(options.outputDirectory, "metadata.json");
  const metadata = JSON.parse(await readFile(metadataPath, "utf8"));
  metadata.generated_at_utc = "2001-01-01T00:00:00Z";
  await writeFile(metadataPath, JSON.stringify(metadata));
  const before = await snapshot(options.outputDirectory);
  assert.equal((await updateIfChanged(options)).changed, false);
  assert.deepEqual(await snapshot(options.outputDirectory), before);

  for (const [index, name] of ["tags.csv", "uids.csv"].entries()) {
    await writeFile(join(options.outputDirectory, name), "changed");
    assert.equal((await updateIfChanged(options)).changed, true);
    assert.deepEqual((await snapshot(options.outputDirectory))[index], before[index]);
    assert.equal(JSON.parse(await readFile(metadataPath, "utf8")).dicom_version, "2026d");
  }

  await writeFile(options.sourcePath, xml.replace("2026d", "2026e"));
  assert.equal((await updateIfChanged(options)).changed, true);
  assert.equal(JSON.parse(await readFile(metadataPath, "utf8")).dicom_version, "2026e");
  const changed = await snapshot(options.outputDirectory);
  await writeFile(options.sourcePath, "invalid XML");
  await assert.rejects(updateIfChanged(options));
  assert.deepEqual(await snapshot(options.outputDirectory), changed);
});

test("workflow creates missing output and surfaces malformed existing metadata", async t => {
  const options = await fixture(t);
  assert.equal((await updateIfChanged(options)).changed, true);
  const metadataPath = join(options.outputDirectory, "metadata.json");
  await writeFile(metadataPath, "not json");
  const before = await snapshot(options.outputDirectory);
  await assert.rejects(updateIfChanged(options), SyntaxError);
  assert.deepEqual(await snapshot(options.outputDirectory), before);
});

test("CLI accepts local source and output options and rejects invalid arguments", async t => {
  const { sourcePath, outputDirectory } = await fixture(t);
  const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
  const result = run("--source-path", sourcePath, "--output-directory", outputDirectory);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /2026d : 4 tags, 2 UIDs/);
  assert.equal(run("--source-path").status, 1);
  assert.equal(run("--unknown").status, 1);
  const unchanged = run("--source-path", sourcePath, "--output-directory", outputDirectory, "--update-if-changed");
  assert.equal(unchanged.status, 0, unchanged.stderr);
  assert.match(unchanged.stdout, /Dictionary unchanged/);
});

test("parses prefixed DocBook elements", () => {
  const prefixed = xml.replace('xmlns="http://docbook.org/ns/docbook"', 'xmlns:d="http://docbook.org/ns/docbook"')
    .replace(/<(\/?)(book|subtitle|table|tbody|tr|td|emphasis)(?=[\s/>])/g, "<$1d:$2");
  assert.equal(parseDictionary(prefixed).tags.length, 4);
});
