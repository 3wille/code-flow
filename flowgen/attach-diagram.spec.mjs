import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { attachDiagram } from './attach-diagram.mjs'

test('attaches only the chosen diagram and resolves anchors at the pinned revisions', t => {
    const repo = mkdtempSync(join(tmpdir(), 'code-flow-diagram-'))
    t.after(() => rmSync(repo, { recursive: true, force: true }))
    const git = (...args) => execFileSync('git', ['-c', 'user.name=Test', '-c',
        'user.email=test@example.org', '-c', 'commit.gpgsign=false', '-C', repo, ...args],
        {encoding:'utf8', windowsHide:true}).trim()
    git('init', '-q')
    writeFileSync(join(repo,'before.ts'), 'const previous = true\nrun()\n')
    git('add','.')
    git('commit','-qm','Before')
    const merge = git('rev-parse','HEAD')
    git('mv','before.ts','after.ts')
    writeFileSync(join(repo,'after.ts'), 'const previous = true\nrun()\nreport()\n')
    writeFileSync(join(repo,'extra.ts'), 'export function report() { other() }\n')
    git('add','.')
    git('commit','-qm','After')
    const head = git('rev-parse','HEAD')
    writeFileSync(join(repo,'after.ts'), 'dirty checkout\n')
    const unrelated = {title:'Another flow', steps:[{purpose:'Elsewhere', files:['extra.ts']}]}
    const bundle = {format:'flowgen-pr-review-v1', merge, head, flows:[
        {title:'Connect', steps:[{purpose:'Execute',files:['after.ts']}]}, unrelated,
    ]}
    const diagram = {steps:[{id:'Run',file:'after.ts',sequence:0,depth:0,
        anchors:[{text:'run()',side:'base'}, {text:'report()'}]},
        {id:'Report',file:'extra.ts',sequence:0,depth:1,anchors:['other()']}],
        edges:[{from:'Run',fromAnchor:1,to:'Report',kind:'call',label:'report'}]}
    const result = attachDiagram(repo,bundle,'Connect',diagram)
    assert.equal(result.flows[0].steps[0].node,'Run')
    assert.deepEqual(result.flows[0].graph.nodes[0].anchors.map(a=>a.line),[2,3])
    assert.deepEqual(result.flows[0].graph.edges,diagram.edges)
    assert.equal(result.flows[1],unrelated)
    assert.equal(bundle.flows[0].graph,undefined)
    assert.throws(()=>attachDiagram(repo,bundle,'missing',diagram), /Expected one review flow/)
    assert.throws(()=>attachDiagram(repo,{...bundle,flows:bundle.flows.slice(0,1)},'Connect',diagram),
        /file list differs/)
})
