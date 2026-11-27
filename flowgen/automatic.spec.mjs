import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { generate } from './automatic.mjs'

test('pinned rules, flow definitions and source relationships cover successive revisions', (t) => {
    const repo = mkdtempSync(join(tmpdir(), 'flowgen-review-'))
    t.after(() => rmSync(repo, { recursive: true, force: true }))
    const git = (...args) => execFileSync('git', ['-C', repo, ...args], { encoding: 'utf8' }).trim()
    const write = (path, body) => {
        mkdirSync(dirname(join(repo, path)), { recursive: true })
        writeFileSync(join(repo, path), body)
    }
    const commit = () => {
        git('add', '-A')
        git('-c', 'commit.gpgsign=false', 'commit', '-qm', 'fixture')
        return git('rev-parse', 'HEAD')
    }
    git('init', '-q')
    git('config', 'user.name', 'Test')
    git('config', 'user.email', 'test@example.invalid')
    write('old.ts', 'export const renamed = 42\n')
    write('obsolete.ts', 'export const retired = true\n')
    write(
        '.flowgen/review-rules.json',
        JSON.stringify([
            {
                title: 'Migrate account',
                steps: [
                    { purpose: 'Move implementation', paths: ['**/old.ts'] },
                    { purpose: 'Retire legacy lookup', paths: ['obsolete.ts'] },
                ],
            },
        ]),
    )
    write(
        'flows/connect.flow.json',
        JSON.stringify({
            title: 'Reconnect',
            steps: [
                { id: 'entry', file: 'connect.ts', depth: 0, sequence: 0 },
                { id: 'unmodified', file: 'unchanged.ts', depth: 0, sequence: 1 },
                { id: 'lookup', file: 'lookup.ts', depth: 1, sequence: 0 },
                { id: 'orphan', file: 'update.ts', depth: 1, sequence: 1 },
            ],
            edges: [
                { from: 'lookup', to: 'entry', kind: 'return', label: 'identity or missing' },
                { from: 'entry', to: 'lookup', kind: 'call', label: 'account linked' },
                { from: 'unmodified', to: 'orphan', kind: 'call', label: 'skipped caller' },
                { from: 'lookup', to: 'unmodified', kind: 'return', label: 'unrelated result' },
            ],
        }),
    )
    const base = commit()
    renameSync(join(repo, 'old.ts'), join(repo, 'moved.ts'))
    rmSync(join(repo, 'obsolete.ts'))
    write('connect.ts', 'export const connect = true')
    write('lookup.ts', 'export const lookup = true')
    write('update.ts', 'export const update = true')
    write('apps/a/handlers/load.ts', "import { read } from '../../../lib/store.js'")
    write('lib/store.ts', 'export const read = () => 42')
    write('lib/store.spec.ts', '// persistence test')
    write('README.md', 'Review instructions')
    const first = commit()
    const run = (revision) => generate(repo, base, revision)
    const result = run(first)
    const group = (title) => result.flows.find((f) => f.title === title).steps
    assert.deepEqual(
        group('Migrate account').flatMap((s) => s.files),
        ['moved.ts', 'obsolete.ts'],
    )
    assert.deepEqual(group('Reconnect'), [
        { purpose: 'entry', files: ['connect.ts'], depth: 0, sequence: 0 },
        { purpose: 'lookup', files: ['lookup.ts'], depth: 1, sequence: 0, parent: 0,
            call_label: 'account linked', return_label: 'identity or missing' },
        { purpose: 'orphan', files: ['update.ts'], depth: 0, sequence: 1 },
    ])
    assert.deepEqual(
        group('load · related modules')
            .flatMap((s) => s.files)
            .sort(),
        ['apps/a/handlers/load.ts', 'lib/store.spec.ts', 'lib/store.ts'],
    )
    const all = (r) => r.flows.flatMap((f) => f.steps.flatMap((s) => s.files)).sort()
    assert.deepEqual(
        all(result),
        git('diff', '--name-only', '--find-renames', base, first).split('\n').sort(),
    )
    write('apps/a/handlers/load.ts', '// import removed at the next head')
    const second = commit()
    assert.deepEqual(run(first), result)
    assert.equal(run(second).head, second)
    assert.ok(!run(second).flows.some((f) => f.title === 'load · related modules'))
    assert.deepEqual(all(run(second)), all(result))
    assert.deepEqual(run(base).flows, [])
})
