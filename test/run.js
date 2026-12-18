'use strict';

const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const root = path.resolve(__dirname, '..');
const repo = path.dirname(root);
const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'segel-grammar-'));

function cli(args) {
  const result = spawnSync('tree-sitter', args, { cwd: root, encoding: 'utf8' });
  if (result.error) throw result.error;
  assert.notEqual(result.status, null, `tree-sitter terminated by ${result.signal}`);
  return result;
}

function success(args) {
  const result = cli(args);
  assert.equal(result.status, 0, result.stderr);
  return result.stdout;
}

function files(directory, extension) {
  if (!fs.existsSync(directory)) return [];
  return fs.readdirSync(directory).filter(name => name.endsWith(extension))
    .sort().map(name => path.join(directory, name));
}

try {
  const library = path.join(temporary, 'segel.so');
  success(['build', '-o', library]);
  const parser = ['--lib-path', library, '--lang-name', 'segel'];
  const valid = [
    ...files(path.join(root, 'test/corpus/valid'), '.sg'),
    ...['examples', 'examples/packet-project', 'examples/stream-project', 'examples/hex-dump', 'examples/chip8',
      'examples/framebuffer', 'stdlib', 'stdlib/examples', 'benchmarks/scalar', 'benchmarks/authoring']
      .flatMap(directory => files(path.join(repo, directory), '.sg')),
  ];
  const invalid = files(path.join(root, 'test/corpus/invalid'), '.sg');

  for (const [paths, wanted] of [[valid, true], [invalid, false]]) {
    assert.ok(paths.length > 0, 'missing grammar fixtures');
    const result = cli(['parse', ...parser, '--quiet', '--json-summary', ...paths]);
    assert.equal(result.status, wanted ? 0 : 1, result.stderr);
    const summaryStart = result.stdout.indexOf('\n{') + 1;
    const summaries = JSON.parse(result.stdout.slice(summaryStart)).parse_summaries;
    assert.equal(summaries.length, paths.length);
    for (const summary of summaries) {
      assert.equal(summary.successful, wanted, summary.file);
    }
    console.log(`Verified ${summaries.length} ${wanted ? 'valid' : 'invalid'} sources`);
  }

  const sample = path.join(root, 'test/corpus/valid/frame.sg');
  const queries = files(path.join(root, 'queries'), '.scm');
  const zed = files(path.join(repo, 'editors/zed/languages/segel'), '.scm');
  for (const file of queries) success(['query', ...parser, '--quiet', file, sample]);
  for (const file of zed) {
    const canonical = path.join(root, 'queries', path.basename(file));
    assert.deepEqual(fs.readFileSync(file), fs.readFileSync(canonical), file);
  }
  const outline = success(['query', ...parser, path.join(root, 'queries/outline.scm'), sample]);
  assert.match(outline, /name, .*text: `DecodeError`/);
  assert.match(outline, /name, .*text: `classify`/);
  assert.doesNotMatch(outline, /name, .*text: `Truncated`/);
  const structs = path.join(repo, 'examples/packet-table.sg');
  const structOutline = success(['query', ...parser, path.join(root, 'queries/outline.scm'), structs]);
  assert.match(structOutline, /name, .*text: `Address`/);
  const names = success(['parse', ...parser, structs]);
  assert.match(names, /struct_declaration/);
  assert.match(names, /struct_expression/);
  const runnables = success(['query', ...parser, path.join(root, 'queries/runnables.scm'), sample]);
  assert.match(runnables, /run, .*text: `main`/);
  console.log(`Verified ${queries.length} queries and ${zed.length} Zed copies`);
} finally {
  fs.rmSync(temporary, { force: true, recursive: true });
}
