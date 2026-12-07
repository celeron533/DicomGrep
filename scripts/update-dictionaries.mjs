import { DOMParser } from "@xmldom/xmldom";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const sourceUrl = "https://dicom.nema.org/medical/dicom/current/source/docbook/part06/part06.xml";
const defaultOutput = resolve(dirname(fileURLToPath(import.meta.url)), "../data");
const tagHeaders = ["Tag", "Name", "Keyword", "VR", "VM", "IsRetired"];
const uidHeaders = ["UID", "Name", "Keyword", "Type", "IsRetired"];
const collator = new Intl.Collator("en", { sensitivity: "variant" });

function children(element, name) {
  return Array.from(element.childNodes).filter(node => node.nodeType === 1 && node.localName === name);
}

function cells(row) {
  return children(row, "td").map(cell =>
    cell.textContent.replace(/[\u200B\uFEFF]/g, "").replace(/[\s\u0085]+/g, " ").trim());
}

function csv(headers, rows) {
  const quote = value => `"${String(value).replace(/"/g, '""')}"`;
  return [headers, ...rows].map(row => row.map(quote).join(",")).join("\r\n") + "\r\n";
}

export function parseDictionary(xml) {
  const document = new DOMParser({
    onError: (level, message) => { throw new Error(`Invalid XML (${level}): ${message}`); },
  }).parseFromString(xml, "application/xml");
  const elements = Array.from(document.getElementsByTagName("*"));
  const subtitle = elements.find(element => element.localName === "subtitle");
  const edition = subtitle?.textContent.match(/\bDICOM\s+PS3\.6\s+(\d{4}[a-z])\b/i)?.[1];
  if (!edition) throw new Error("Missing or invalid DICOM PS3.6 edition in XML subtitle");

  function rows(tableId, count) {
    const table = elements.find(element => element.localName === "table" &&
      element.getAttributeNS("http://www.w3.org/XML/1998/namespace", "id") === tableId);
    if (!table) throw new Error(`Missing standard table: ${tableId}`);
    return children(table, "tbody").flatMap(body => children(body, "tr")).map(row => {
      const values = cells(row);
      if (values.length !== count) throw new Error(`Unexpected columns in ${tableId}`);
      return values;
    });
  }

  const tags = ["table_6-1", "table_7-1", "table_8-1"].flatMap(id =>
    rows(id, 6).map(values => [...values.slice(0, 5), String(/RET/i.test(values[5]))]));
  const uids = rows("table_A-1", 5).map(values =>
    [...values.slice(0, 4), String(/\(Retired\)/i.test(values[1]))]);
  if (!tags.length || !uids.length) throw new Error("Dictionary tables must not be empty");
  tags.sort((a, b) => collator.compare(a[0], b[0]));
  uids.sort((a, b) => collator.compare(a[0], b[0]));
  return { edition, tags, uids };
}

export async function downloadXml(fetchImpl = fetch) {
  const response = await fetchImpl(sourceUrl, { signal: AbortSignal.timeout(120_000) });
  if (!response.ok) throw new Error(`Could not download DICOM XML: HTTP ${response.status}`);
  return response.text();
}

export async function generateDictionaries({ sourcePath, outputDirectory, fetchImpl } = {}) {
  const xml = sourcePath ? await readFile(sourcePath, "utf8") : await downloadXml(fetchImpl);
  const { edition, tags, uids } = parseDictionary(xml);
  const metadata = {
    dicom_version: edition,
    generated_at_utc: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
    source: sourcePath ? "local XML" : sourceUrl,
  };
  await mkdir(outputDirectory, { recursive: true });
  await writeFile(join(outputDirectory, "tags.csv"), csv(tagHeaders, tags), "utf8");
  await writeFile(join(outputDirectory, "uids.csv"), csv(uidHeaders, uids), "utf8");
  await writeFile(join(outputDirectory, "metadata.json"), JSON.stringify(metadata, null, 2).replace(/\n/g, "\r\n") + "\r\n", "utf8");
  return { edition, tags: tags.length, uids: uids.length };
}

async function readOptional(path) {
  try { return await readFile(path); }
  catch (error) {
    if (error.code === "ENOENT") return null;
    throw error;
  }
}

export async function updateIfChanged({ sourcePath, outputDirectory, fetchImpl } = {}) {
  const temporary = await mkdtemp(join(tmpdir(), "dicom-grep-dictionaries-"));
  try {
    const result = await generateDictionaries({ sourcePath, outputDirectory: temporary, fetchImpl });
    const metadata = await readOptional(join(outputDirectory, "metadata.json"));
    let changed = !metadata || JSON.parse(metadata.toString("utf8")).dicom_version !== result.edition;
    for (const name of ["tags.csv", "uids.csv"]) {
      const current = await readOptional(join(outputDirectory, name));
      const generated = await readFile(join(temporary, name));
      if (!current || !current.equals(generated)) changed = true;
    }
    if (changed) {
      await mkdir(outputDirectory, { recursive: true });
      for (const name of ["tags.csv", "uids.csv", "metadata.json"]) {
        await writeFile(join(outputDirectory, name), await readFile(join(temporary, name)));
      }
    }
    return { ...result, changed };
  } finally {
    await rm(temporary, { recursive: true, force: true });
  }
}

function parseArgs(args) {
  const options = { outputDirectory: defaultOutput, updateIfChanged: false };
  for (let index = 0; index < args.length; index++) {
    const arg = args[index];
    if (arg === "--update-if-changed") {
      options.updateIfChanged = true;
    } else if (arg === "--source-path" || arg === "--output-directory") {
      const value = args[++index];
      if (!value || value.startsWith("--")) throw new Error(`Missing value for ${arg}`);
      if (arg === "--source-path") options.sourcePath = resolve(value);
      else options.outputDirectory = resolve(value);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  const result = options.updateIfChanged
    ? await updateIfChanged(options)
    : await generateDictionaries(options);
  console.log(`${result.edition} : ${result.tags} tags, ${result.uids} UIDs`);
  if (options.updateIfChanged) console.log(result.changed ? "Dictionary updated" : "Dictionary unchanged");
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch(error => {
    console.error(`Dictionary update failed: ${error.message}`);
    process.exitCode = 1;
  });
}
