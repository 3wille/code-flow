import { execFileSync } from 'node:child_process'
import { readFileSync, realpathSync } from 'node:fs'
import { homedir } from 'node:os'
import { isAbsolute, join, relative, resolve, sep } from 'node:path'
import { pathToFileURL } from 'node:url'
import { pinnedGraphSource, resolveDiagramGraph } from './automatic.mjs'

// Attach the *same* authored diagram used by Flowgen's PNG renderer. Keep the
// existing review's file ownership, other flows, and both Git revisions intact.
export function attachDiagram(repo, bundle, flowTitle, diagram) {
    const git = (...args) => execFileSync('git', ['-C', repo, ...args], {
        encoding: 'utf8', windowsHide: true, maxBuffer: 32 * 1024 * 1024,
    })
    const root = realpathSync(repo)
    if (realpathSync(git('rev-parse', '--absolute-git-dir').trim()) !== join(root, '.git') ||
        realpathSync(git('rev-parse', '--path-format=absolute', '--git-common-dir').trim()) !== join(root, '.git'))
        throw Error('Use the separate review clone')
    for (const dir of [join(homedir(), 'plancraft'), process.env.CODE_FLOW_PROTECTED_ROOT].filter(Boolean)) {
        let protectedDir = resolve(dir)
        try { protectedDir = realpathSync(dir) } catch (e) { if (e.code !== 'ENOENT') throw e }
        const rel = relative(protectedDir, root)
        if (rel === '' || (!rel.startsWith('..' + sep) && rel !== '..' && !isAbsolute(rel)))
            throw Error('Use the separate review clone')
    }
    if (bundle.format !== 'flowgen-pr-review-v1' ||
        ![bundle.merge, bundle.head].every(sha => /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/.test(sha)))
        throw Error('Expected a review export with pinned Git commits')
    for (const sha of [bundle.merge, bundle.head]) {
        if (git('rev-parse', '--verify', sha + '^{commit}').trim() !== sha)
            throw Error('Missing review commit ' + sha)
    }
    const matches = bundle.flows.filter(f => f.title === flowTitle)
    if (matches.length !== 1) throw Error('Expected one review flow named ' + flowTitle)
    const entries = git('diff', '--name-status', '--find-renames', '-z',
        bundle.merge, bundle.head, '--').split('\0')
    const changed = new Set(), oldPaths = new Map()
    for (let i = 0; entries[i];) {
        const status = entries[i++], before = entries[i++]
        const after = /^[RC]/.test(status) ? entries[i++] : before
        changed.add(after)
        oldPaths.set(after, before)
    }
    const owned = bundle.flows.flatMap(f => f.steps.flatMap(s => s.files))
    if (changed.size !== owned.length || new Set(owned).size !== owned.length ||
        owned.some(file => !changed.has(file)))
        throw Error('Review file list differs from the pinned comparison')
    const read = pinnedGraphSource(repo, bundle.merge, bundle.head, oldPaths)
    const graph = resolveDiagramGraph(diagram, read, changed)
    const flows = bundle.flows.map(flow => {
        if (flow !== matches[0]) return flow
        const steps = flow.steps.map(({node, ...step}) => {
            const candidates = graph.nodes.filter(n => n.file === step.files[0])
            // Never guess which of two distinct behaviors in one file owns its supports.
            const owner = graph.nodes.find(n => n.id === node) ??
                (candidates.length === 1 ? candidates[0] : undefined)
            return owner ? {...step, node:owner.id} : step
        })
        return {...flow, steps, graph}
    })
    return {...bundle, flows}
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    try {
        const [repo, review, title, diagram] = process.argv.slice(2)
        if (!diagram || process.argv.length !== 6)
            throw Error('Usage: node flowgen/attach-diagram.mjs REVIEW_CLONE REVIEW.json "FLOW TITLE" DIAGRAM.flow.json')
        const json = path => JSON.parse(readFileSync(path, 'utf8').replace(/^\uFEFF/, ''))
        console.log(JSON.stringify(attachDiagram(repo, json(review), title, json(diagram)), null, 2))
    } catch (error) {
        console.error(error.message)
        process.exitCode = 1
    }
}
