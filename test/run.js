#!/usr/bin/env node
/**
 * Corpus validation for the Segel Tree-sitter grammar.
 *
 * Parses every fixture in test/corpus/valid/ and asserts that no ERROR
 * nodes are produced, then parses test/corpus/invalid/ and asserts that
 * each is rejected with at least one ERROR node. Also cross-checks every
 * .sg file in the Segel repository's examples/ and benchmarks/ directories.
 */

'use strict';

const { execFileSync } = require('child_process');
const path = require('path');
const fs = require('fs');

const ROOT = path.resolve(__dirname, '..');
const VALID_DIR = path.join(ROOT, 'test', 'corpus', 'valid');
const INVALID_DIR = path.join(ROOT, 'test', 'corpus', 'invalid');

let failures = 0;

function parse(sourceFile) {
  let output;
  try {
    output = execFileSync('tree-sitter', ['parse', sourceFile], {
      cwd: ROOT,
      encoding: 'utf8',
      maxBuffer: 50 * 1024 * 1024,
    });
  } catch (err) {
    output = err.stdout || err.stderr || String(err);
  }
  return output;
}

function countErrors(output) {
  return (output.match(/\(ERROR /g) || []).length;
}

function check(dir, expectErrors, label) {
  const files = fs
    .readdirSync(dir)
    .filter((f) => f.endsWith('.sg'))
    .sort();
  for (const file of files) {
    const full = path.join(dir, file);
    const output = parse(full);
    const errors = countErrors(output);
    const ok = expectErrors ? errors > 0 : errors === 0;
    if (!ok) {
      failures += 1;
      console.error(
        `FAIL ${label}/${file}: expected ${expectErrors ? '>0' : '0'} ` +
          `ERROR nodes, got ${errors}`,
      );
    } else {
      console.log(`ok   ${label}/${file} (errors=${errors})`);
    }
  }
}

// Cross-check every .sg file the compiler actually accepts.
const segelRoot = path.resolve(ROOT, '..');
const exampleGlobs = [
  path.join(segelRoot, 'examples'),
  path.join(segelRoot, 'benchmarks', 'scalar'),
  path.join(segelRoot, 'benchmarks', 'authoring'),
];
for (const dir of exampleGlobs) {
  if (!fs.existsSync(dir)) continue;
  const files = fs
    .readdirSync(dir)
    .filter((f) => f.endsWith('.sg'))
    .sort();
  check(dir, false, `segel:${path.relative(segelRoot, dir)}`);
}

check(VALID_DIR, false, 'valid');
check(INVALID_DIR, true, 'invalid');

console.log(failures === 0 ? '\nALL CORPUS CHECKS PASSED' : `\n${failures} FAILURES`);
process.exit(failures === 0 ? 0 : 1);
