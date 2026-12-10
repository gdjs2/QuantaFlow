import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";

const directory = resolve(dirname(fileURLToPath(import.meta.url)), "../src/i18n/locales");
const english = JSON.parse(readFileSync(resolve(directory, "en.json"), "utf8"));
const simplifiedChinese = JSON.parse(readFileSync(resolve(directory, "zh-CN.json"), "utf8"));

function flatten(value, prefix = "", result = new Map()) {
  for (const [key, child] of Object.entries(value)) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (typeof child === "string") result.set(path, child);
    else flatten(child, path, result);
  }
  return result;
}

const source = flatten(english);
const translated = flatten(simplifiedChinese);
const errors = [];

for (const [key, sourceText] of source) {
  const translatedText = translated.get(key);
  if (translatedText === undefined) {
    errors.push(`Missing Simplified Chinese translation: ${key}`);
    continue;
  }
  const variables = (text) => [...text.matchAll(/\{\{\s*(\w+)\s*\}\}/g)].map((match) => match[1]).sort();
  if (JSON.stringify(variables(sourceText)) !== JSON.stringify(variables(translatedText))) {
    errors.push(`Interpolation variables differ: ${key}`);
  }
}

for (const key of translated.keys()) {
  if (!source.has(key)) errors.push(`Unexpected Simplified Chinese translation key: ${key}`);
}

if (errors.length) {
  console.error(errors.join("\n"));
  process.exitCode = 1;
} else {
  console.log(`Translation coverage OK: ${source.size} keys (en, zh-CN).`);
}
