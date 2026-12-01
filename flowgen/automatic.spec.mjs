import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { authoredGroups, generate, pinnedGraphSource, resolveDiagramGraph } from './automatic.mjs'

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

test('tracked graph keeps unchanged glue, cross-runtime handoff and statement-specific evidence', (t) => {
    const repo = mkdtempSync(join(tmpdir(), 'flowgen-graph-'))
    t.after(() => rmSync(repo, { recursive: true, force: true }))
    const git = (...args) => execFileSync('git', ['-C', repo, ...args], { encoding: 'utf8' }).trim()
    const write = (p, text) => writeFileSync(join(repo, p), text)
    const commit = () => {
        git('add', '-A')
        git('-c', 'commit.gpgsign=false', 'commit', '-qm', 'fixture')
        return git('rev-parse', 'HEAD')
    }
    git('init', '-q')
    git('config', 'user.name', 'Test')
    git('config', 'user.email', 'test@example.invalid')
    mkdirSync(join(repo, 'flows'))
    write('ui.ts', 'return await send()\n')
    write('rpc.ts', 'return http.post(data)\n')
    write('api.ts', 'throw UnknownError()\n')
    const before = commit()
    write('api.ts', 'throw Conflict()\n')
    write('ui.ts', 'return await send()\nif (e.conflict) explain()\n')
    write('ui.spec.ts', 'expect(explain).toHaveBeenCalled()\n')
    const definition = { title: 'Submit', steps: [
        { id: 'Submit', summary: 'The UI submits the draft and explains conflicts.', file: 'ui.ts', sequence: 0, depth: 0, anchors: [
            { kind: 'call', text: 'await send()', show: 'Send request' },
            { kind: 'if', text: 'if (e.conflict)', show: 'Explain conflict', related: [
                { file: 'ui.spec.ts', label: 'Checks conflict explanation', text: 'expect(explain)' },
            ] },
        ] },
        { id: 'RPC', file: 'rpc.ts', depth: 1, sequence: 0, review: {purpose:'Send the draft to the API.'},
          anchors: ['http.post(data)'] },
        { id: 'API', file: 'api.ts', depth: 0, sequence: 1, anchors: [
            { text: 'throw Conflict()', kind: 'error', show: 'Conflict' },
            { side: 'base', text: 'throw UnknownError()', kind: 'error', show: 'Previously generic' },
        ] },
    ], edges: [
        { from: 'Submit', to: 'RPC', fromAnchor: 0, kind: 'call', label: 'draft' },
        { from: 'RPC', to: 'API', kind: 'handoff', label: 'submit RPC' },
        { from: 'API', to: 'RPC', kind: 'response', label: 'conflict' },
        { from: 'RPC', to: 'Submit', kind: 'return', label: 'typed error' },
    ] }
    write('flows/submit.flow.json', JSON.stringify(definition))
    write('flows/submit-twice.flow.json', JSON.stringify({ ...definition, title: 'Another trigger' }))
    write('flows/unrelated.flow.json', JSON.stringify({ title: 'Unchanged feature', steps: [
        { id: 'Missing', file: 'absent.ts', depth: 0, sequence: 0, anchors: ['stale anchor'] },
    ] }))
    const head = commit()
    write('ui.ts', 'uncommitted unrelated text')
    const bundle = generate(repo, before, head)
    const flow = bundle.flows.find((f) => f.title === 'Submit')
    const second = bundle.flows.find((f) => f.title === 'Another trigger')
    assert.ok(second.graph)
    assert.ok(!second.steps.length || !flow.steps.length)
    assert.ok(!bundle.flows.some((f) => f.title === 'Unchanged feature'))
    assert.deepEqual(flow.graph.edges, definition.edges)
    assert.deepEqual(flow.graph.nodes.map((n) => n.id), ['Submit', 'RPC', 'API'])
    assert.equal(flow.graph.nodes[0].summary, 'The UI submits the draft and explains conflicts.')
    assert.equal(flow.graph.nodes[1].summary, 'Send the draft to the API.')
    assert.ok(!Object.hasOwn(flow.graph.nodes[2], 'summary'))
    assert.deepEqual(flow.graph.nodes[0].anchors[1], { kind: 'if', show: 'Explain conflict',
        side: 'head', line: 2, source: 'if (e.conflict) explain()', related: [{
            file: 'ui.spec.ts', label: 'Checks conflict explanation', line: 1, side: 'head',
            source: 'expect(explain).toHaveBeenCalled()',
        }] })
    assert.equal(flow.graph.nodes[2].anchors[1].side, 'base')
    const files = ['ui.ts', 'ui.spec.ts', 'api.ts', 'other.txt']
    const source = pinnedGraphSource(repo, before, head)
    const shared = { ...definition, title: 'A second trace', description: ' The submitter can recover from a conflict without losing the draft. ' }
    const authored = authoredGroups([definition, shared], files, source)
    assert.deepEqual(authored[0].graph, flow.graph)
    assert.deepEqual(authored[1].graph.nodes, flow.graph.nodes)
    assert.deepEqual(authored[1].steps, [])
    assert.equal(authored[1].description, 'The submitter can recover from a conflict without losing the draft.')
    assert.ok(!Object.hasOwn(authored[0], 'description'))
    assert.deepEqual(authored.flatMap((f) => f.steps.flatMap((s) => s.files)), files)
    assert.equal(authored[2].title, 'Unassigned changes')
})

test('node summaries preserve authored wording and recover useful legacy purposes', () => {
    const node = fields => resolveDiagramGraph({ steps: [{
        id:'Load', file:'load.ts', depth:0, sequence:0, anchors:['lookup()'], ...fields,
    }] }, () => 'return lookup()', new Set()).nodes[0]
    assert.equal(node({ summary:'Read the active account.', review:{purpose:'Earlier purpose.'} }).summary,
        'Read the active account.')
    assert.equal(node({ summary:'  load. ', purpose:'readAccount · Return the\n current account.' }).summary,
        'Return the current account.')
    assert.ok(!Object.hasOwn(node({ purpose:'Load' }), 'summary'))
})

test('anchor checks handle repeated text, scoped source, invalid evidence and edges', () => {
    const lines = 'function one() {\n  return lookup()\n}\nfunction two() {\n  return lookup()\n}\n'
    const step = { id: 'Load', file: 'load.ts', depth: 0, sequence: 0, anchors: ['return lookup()'] }
    const resolve = (patch, edges = []) => resolveDiagramGraph({ steps: [{ ...step, ...patch }], edges },
        () => lines, new Set(['load.ts']))
    assert.throws(() => resolve({}), /matched 2 lines/)
    assert.equal(resolve({ symbol: 'two' }).nodes[0].anchors[0].line, 5)
    assert.equal(resolve({ anchors: [{ text: 'lookup()', nth: 2 }] }).nodes[0].anchors[0].line, 5)
    assert.throws(() => resolve({ anchors: ['absent'] }), /matched 0 lines/)
    assert.throws(() => resolve({ anchors: [{ text: 'function one', related: [
        { file: 'unchanged.ts', label: 'Test' },
    ] }] }), /Unknown related/)
    assert.throws(() => resolve({ file: '../escape' }), /repository-relative/)
    assert.throws(() => resolve({ symbol: 'two' }, [{ from: 'Load', to: 'Missing', kind: 'call' }]), /endpoint/)
    assert.throws(() => resolve({ symbol: 'two' }, [{ from: 'Load', to: 'Load', kind: 'unknown' }]), /edge kind/)
})

test('calls from several cases keep their verified source row independent of edge order', () => {
    const source = () => 'if (match) reuse()\nif (changed) replace()\nclaim()\nresume()\n'
    const steps = [
        { id: 'Choose', file: 'choose.ts', sequence: 0, depth: 0,
          anchors: ['if (match)', 'if (changed)'] },
        { id: 'Claim', file: 'change.ts', sequence: 0, depth: 1, anchors: ['claim()'] },
        { id: 'Resume', file: 'change.ts', sequence: 1, depth: 1, anchors: ['resume()'] },
    ]
    const edges = [
        { from: 'Choose', to: 'Resume', kind: 'call', label: 'changed', fromAnchor: 1 },
        { from: 'Choose', to: 'Claim', kind: 'call', label: 'before resuming', fromAnchor: 1 },
        { from: 'Claim', to: 'Choose', kind: 'return', label: 'claim result' },
    ]
    const resolve = edges => resolveDiagramGraph({ steps, edges }, source, new Set())
    assert.deepEqual(resolve(edges).edges, edges)
    for (const fromAnchor of [-1, 2, 1.5, '1', null]) {
        assert.throws(() => resolve([{ ...edges[0], fromAnchor }]), /Invalid fromAnchor for Choose → Resume/)
    }
    // The reverse edge has a different source box with just one anchor.
    assert.throws(() => resolve([{ ...edges[2], fromAnchor: 1 }]), /Invalid fromAnchor for Claim → Choose/)
})
