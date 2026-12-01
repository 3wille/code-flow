import { execFileSync } from 'node:child_process'
import { posix } from 'node:path'

const test = /(?:[._-](?:spec|test)\.|\/(?:tests?|specs?|__tests__|__snapshots__)\/|\/test_)/i
const stem = (path) =>
    posix
        .basename(path)
        .split('.')[0]
        .replace(/^test_|_test$/g, '')
const words = (name) =>
    name
        .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
        .replace(/[-_.]+/g, ' ')
        .trim()
const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0)

function glob(pattern) {
    if (typeof pattern !== 'string' || !pattern.length)
        throw Error('Expected a nonempty repository path pattern')
    // Double-star followed by slash also matches zero directories.
    const parts = pattern.match(/\*\*\/|\*\*|\*|[^*]+/g)
    return new RegExp(
        '^' +
            parts
                .map((p) =>
                    p === '**/'
                        ? '(?:.*/)?'
                        : p === '**'
                          ? '.*'
                          : p === '*'
                            ? '[^/]*'
                            : p.replace(/[.*+?^$()|[\]\\{}]/g, '\\$&'),
                )
                .join('') +
            '$',
    )
}

function role(path) {
    if (test.test('/' + path)) return 'Verify behavior'
    if (/\/(?:endpoints?|handlers?|routes?|controllers?|commands?)\//i.test('/' + path))
        return 'Receive the request'
    if (/\/(?:flows?|services?|jobs?|workers?)\//i.test('/' + path)) return 'Coordinate the operation'
    if (/repositor|firestore|\/(?:db|storage|migrations?)\//i.test(path)) return 'Read or persist data'
    if (/\/(?:locales?|translations?|i18n)\//i.test(path)) return 'Localize the result'
    if (/frontend|\/(?:views?|components?|screens?)\/|\.tsx$/i.test(path)) return 'Present the result'
    if (/schema|contract|\/(?:types?|models?)\//i.test(path)) return 'Define the data contract'
    if (/^docs\/|\.md$/i.test(path)) return 'Document the behavior'
    return 'Implementation and supporting changes'
}

function area(path) {
    const parts = path.split('/')
    if (['pkgs', 'packages', 'apps', 'libs', 'crates'].includes(parts[0]) && parts.length > 2)
        return parts[1]
    if (['src', 'lib'].includes(parts[0]) && parts.length > 2) return parts[1]
    return parts.length > 1 ? parts[0] : 'Repository root'
}

const anchorKinds = new Set(['step', 'call', 'return', 'if', 'ok', 'error', 'write'])
const edgeKinds = new Set(['call', 'return', 'handoff', 'response', 'sequence'])

function textField(value, label) {
    if (typeof value !== 'string' || !value.trim()) throw Error('Missing ' + label)
    return value.trim()
}

function nodeSummary(step, title) {
    const normalize = value => value.replace(/[.!?]+$/, '').toLowerCase()
    const summaries = [step.summary, step.review?.purpose, step.purpose]
    for (const [index, value] of summaries.entries()) {
        if (value == null) continue
        if (typeof value !== 'string') throw Error('Invalid summary in ' + step.id)
        let sentence = value.trim().replace(/\s+/g, ' ')
        // Earlier review exports prefixed a purpose with its method name.
        if (index > 0) sentence = sentence.replace(/^[\w$.]+(?:\(\))? · /u, '')
        if (sentence && normalize(sentence) !== normalize(title)) return sentence
    }
}

function repoPath(value) {
    const path = value
    if (typeof path !== 'string' || !path || /^[a-z]:\//i.test(path) || /[\\\0]/.test(path)
        || path.split('/').some((p) => !p || p === '..' || p === '.'))
        throw Error('Expected a repository-relative source file: ' + path)
    return value
}

// Match Flowgen's symbol-scoped anchor convention for TypeScript declarations.
// The body starts after the parameters (which may contain object types).
function symbolScope(lines, symbol, file) {
    if (!symbol) return [0, lines.length]
    const name = symbol.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
    const decl = new RegExp('(function\\s+' + name + '\\b|^\\s*(?:async\\s+)?' + name +
        '\\s*\\(|(?:const|let|var)\\s+' + name + '\\s*=|' + name + ':\\s)')
    const start = lines.findIndex((line) => decl.test(line))
    if (start < 0) throw Error('Unknown symbol ' + symbol + ' in ' + file)
    let parens = 0, braces = 0, body = false, parameters = false
    for (let i = start; i < lines.length; i++) {
        for (const ch of lines[i]) {
            if (!body && ch === '(') { parens++; parameters = true }
            if (!body && ch === ')') parens--
            if (ch === '{' && !parens) { braces++; body = true }
            if (body && ch === '}' && --braces === 0) return [start, i + 1]
        }
        if (!body && parameters && !parens && /=>|;\s*$/.test(lines[i])) return [start, i + 1]
    }
    return [start, lines.length]
}

export function pinnedGraphSource(root, merge, head, oldPaths = new Map()) {
    const contents = new Map()
    return (file, side) => {
        const path = side === 'base' ? oldPaths.get(file) ?? file : file
        const object = (side === 'base' ? merge : head) + ':' + repoPath(path)
        if (!contents.has(object)) {
            const source = execFileSync('git', ['-C', root, 'cat-file', 'blob', object],
                { encoding: 'utf8', windowsHide: true, maxBuffer: 128 * 1024 * 1024,
                    stdio: ['ignore', 'pipe', 'pipe'] })
            contents.set(object, source)
        }
        return contents.get(object)
    }
}

/** Resolve Flowgen's author-selected statements against the pinned comparison.
 * Cards may use unchanged source or revisit one file at different line anchors.
 */
export function resolveDiagramGraph(def, readSource, changedPaths) {
    if (!Array.isArray(def.steps) || !def.steps.length) throw Error('Expected Flowgen steps')
    const anchorCounts = new Map(), cells = new Set(), sources = new Map()
    function locate(file, spec, symbol) {
        const side = spec.side ?? 'head'
        if (side !== 'head' && side !== 'base') throw Error('Unknown anchor side in ' + file)
        const key = side + ':' + file
        if (!sources.has(key)) sources.set(key, readSource(file, side).split(/\r?\n/))
        const lines = sources.get(key)
        const needle = textField(spec.text, 'source text for ' + file)
        const [start, end] = symbolScope(lines, symbol, file)
        const hits = []
        for (let i = start; i < end; i++)
            if (lines[i].trim().includes(needle)) hits.push(i)
        if (!hits.length || (spec.nth == null && hits.length !== 1))
            throw Error('Anchor in ' + file + ' matched ' + hits.length + ' lines: ' + needle)
        const nth = spec.nth ?? 1
        if (!Number.isSafeInteger(nth) || nth < 1 || nth > hits.length)
            throw Error('Anchor occurrence out of range in ' + file + ': ' + needle)
        const index = hits[nth - 1]
        return { line: index + 1, side, source: lines[index] }
    }
    const nodes = def.steps.map((step) => {
        const id = textField(step.id, 'node id')
        const file = repoPath(step.file)
        const sequence = step.sequence ?? step.grid?.[0], depth = step.depth ?? step.grid?.[1]
        if (![sequence, depth].every((v) => Number.isSafeInteger(v) && v >= 0 && v <= 4096))
            throw Error('Invalid Flowgen position for ' + id)
        const cell = sequence + ':' + depth
        if (anchorCounts.has(id) || cells.has(cell)) throw Error('Repeated node id or grid position: ' + id)
        cells.add(cell)
        if (step.layer != null && typeof step.layer !== 'string') throw Error('Invalid layer in ' + id)
        if (!Array.isArray(step.anchors) || !step.anchors.length) throw Error('No anchors in ' + id)
        const anchors = step.anchors.map((value) => {
            const spec = typeof value === 'string' ? { text: value } : value
            const location = locate(file, spec, step.symbol)
            const kind = spec.kind ?? 'step'
            if (!anchorKinds.has(kind)) throw Error('Unknown anchor kind in ' + id + ': ' + kind)
            const related = (spec.related ?? []).map((item) => {
                const support = repoPath(item.file)
                if (!changedPaths.has(support)) throw Error('Unknown related changed file: ' + support)
                const label = textField(item.label, 'related change description for ' + support)
                if (item.line != null) throw Error('Use source text to verify related line in ' + support)
                if (!item.text) return { file: support, label }
                return { file: support, label, ...locate(support, item, null) }
            })
            return { kind, show: textField(spec.show ?? location.source, 'statement'), ...location, related }
        })
        anchorCounts.set(id, anchors.length)
        const title = textField(step.title ?? id, 'node title')
        const node = { id, title, layer: step.layer ?? '', file, sequence, depth, anchors }
        const summary = nodeSummary(step, title)
        if (summary) node.summary = summary
        return node
    })
    const edges = (def.edges ?? []).map(({ from, to, kind = 'sequence', label = '', fromAnchor }) => {
        if (!anchorCounts.has(from) || !anchorCounts.has(to)) throw Error('Unknown edge endpoint: ' + from + ' → ' + to)
        if (!edgeKinds.has(kind)) throw Error('Unknown Flowgen edge kind: ' + kind)
        if (typeof label !== 'string') throw Error('Expected an edge label for ' + from)
        const edge = { from, to, kind, label }
        if (fromAnchor !== undefined) {
            if (!Number.isSafeInteger(fromAnchor) || fromAnchor < 0 || fromAnchor >= anchorCounts.get(from))
                throw Error('Invalid fromAnchor for ' + from + ' → ' + to + ': ' + fromAnchor)
            edge.fromAnchor = fromAnchor
        }
        return edge
    })
    return { nodes, edges }
}

// Project a tracked Flowgen diagram onto the steps that still own a patch.
// Only an explicit call edge between retained steps establishes a caller.
function projectDiagram(def, match, anchored) {
    const nodes = []
    for (const step of def.steps) {
        const owned = new Set([step.file, ...(step.review?.files ?? [])])
        for (const anchor of step.anchors ?? [])
            for (const related of anchor.related ?? []) owned.add(related.file)
        const files = match((p) => owned.has(p))
        if (!files.length) continue
        const purpose = step.review?.purpose || step.symbol ||
            step.anchors?.map((a) => a.show).filter(Boolean).join(' · ') || step.id || step.file
        nodes.push({
            step,
            patch: anchored ? { node: step.id, purpose, files } : { purpose, files },
            col: step.sequence ?? step.grid?.[0],
            row: step.depth ?? step.grid?.[1],
        })
    }
    const patches = nodes.map((n) => n.patch)
    const validTrack = (n) => Number.isSafeInteger(n) && n >= 0
    if (!nodes.every((n) => n.step.id && validTrack(n.col) && validTrack(n.row))) return patches
    const index = new Map(nodes.map((n, i) => [n.step.id, i]))
    const callers = new Map()
    for (const edge of def.edges ?? []) {
        const from = index.get(edge.from)
        const to = index.get(edge.to)
        if (edge.kind !== 'call' || from === undefined || to === undefined) continue
        if (nodes[from].row + 1 !== nodes[to].row || callers.has(to)) continue
        callers.set(to, from)
        if (typeof edge.label === 'string' && edge.label.trim()) patches[to].call_label = edge.label
    }
    // Match the reverse edge by both endpoints. A shared helper may return
    // to other callers as well, and the source array need not be in call order.
    for (const edge of def.edges ?? []) {
        if (edge.kind !== 'return' || typeof edge.label !== 'string' || !edge.label.trim()) continue
        const child = index.get(edge.from)
        if (callers.has(child) && callers.get(child) === index.get(edge.to))
            patches[child].return_label = edge.label
    }
    for (const node of [...nodes].sort((a, b) => a.row - b.row)) {
        const caller = callers.get(index.get(node.step.id))
        node.patch.depth = caller === undefined ? 0 : patches[caller].depth + 1
        if (caller !== undefined) node.patch.parent = caller
    }
    // Filtering out unchanged callers or projecting parallel lanes can put
    // two surviving nodes in one cell. Keep them in adjacent columns.
    let next = 0
    for (const column of [...new Set(nodes.map((n) => n.col))].sort((a, b) => a - b)) {
        const widths = new Map()
        for (const { patch } of nodes.filter((n) => n.col === column)) {
            const offset = widths.get(patch.depth) ?? 0
            patch.sequence = next + offset
            widths.set(patch.depth, offset + 1)
        }
        next += Math.max(...widths.values())
    }
    return patches
}

export function generate(root, base, revision, defaults = []) {
    const git = (...args) => execFileSync('git', ['-C', root, ...args], { windowsHide: true, maxBuffer: 128 * 1024 * 1024 })
    const commit = (ref) =>
        git('rev-parse', '--verify', '--end-of-options', ref + '^{commit}')
            .toString()
            .trim()
    const head = commit(revision)
    const merge = git('merge-base', commit(base), head).toString().trim()
    const fields = git('diff', '--raw', '--no-abbrev', '-z', '--find-renames', merge, head, '--')
        .toString()
        .split('\0')
    const files = []
    for (let i = 0; fields[i]; ) {
        const [, , before, after, status] = fields[i++].split(' ')
        const old = fields[i++]
        const path = /^[RC]/.test(status) ? fields[i++] : old
        files.push({ path, old, blob: status === 'D' ? before : after })
    }
    files.sort((a, b) => cmp(a.path, b.path))
    const remaining = new Set(files)
    const flows = []
    const append = (title, steps, graph) => {
        steps = steps.filter((s) => s.files.length)
        if (steps.length || graph) flows.push(graph ? { title, steps, graph } : { title, steps })
    }
    const match = (predicate) => {
        const paths = []
        for (const f of remaining) {
            if (predicate(f.path) || (f.old !== f.path && predicate(f.old))) {
                remaining.delete(f)
                paths.push(f.path)
            }
        }
        return paths
    }
    const configs = git(
        'ls-tree',
        '-r',
        '--name-only',
        '-z',
        head,
        '--',
        '.flowgen',
        'flows',
        '.cursor/skills/flowgen/output',
    )
        .toString()
        .split('\0')
        .filter(Boolean)
        .sort(cmp)
    const read = (path) => {
        try {
            return JSON.parse(git('show', head + ':' + path).toString())
        } catch (e) {
            throw Error('Cannot read ' + path + ': ' + e.message)
        }
    }
    function rules(groups) {
        if (!Array.isArray(groups)) throw Error('Expected an array of Flowgen review groups')
        for (const group of groups) {
            if (!group.title?.trim() || !Array.isArray(group.steps))
                throw Error('Expected a named flow with steps')
            append(
                group.title,
                group.steps.map((s) => {
                    if (!s.purpose?.trim() || !Array.isArray(s.paths) || !s.paths.length)
                        throw Error('Expected a purpose and path patterns in ' + group.title)
                    const patterns = s.paths.map(glob)
                    return {
                        purpose: s.purpose,
                        files: match((path) => patterns.some((p) => p.test(path))),
                    }
                }),
            )
        }
    }
    if (configs.includes('.flowgen/review-rules.json')) rules(read('.flowgen/review-rules.json'))
    const changedPaths = new Set(files.map((f) => f.path))
    const changedNames = new Set([...changedPaths, ...files.map((f) => f.old)])
    const readSource = pinnedGraphSource(root, merge, head, new Map(files.map((f) => [f.path, f.old])))
    for (const path of configs.filter((p) => p.endsWith('.flow.json'))) {
        const def = read(path)
        if (!def.title || !Array.isArray(def.steps)) continue
        const anchored = def.steps.some((s) => s.anchors?.length)
        const steps = projectDiagram(def, match, anchored)
        // A second trace can use the same source at different statements. Keep
        // its graph even when the first trace already owns all of its patches.
        const shared = anchored && def.steps.some((s) => changedNames.has(s.file) ||
            s.review?.files?.some((p) => changedNames.has(p)) ||
            s.anchors?.some((a) => a.related?.some((r) => changedNames.has(r.file))))
        if (steps.length || shared)
            append(def.title, steps, anchored ? resolveDiagramGraph(def, readSource, changedPaths) : null)
    }
    rules(defaults)
    infer([...remaining], root, append)
    return { format: 'flowgen-pr-review-v1', merge, head, flows }
}

// Pi writes the same Flowgen definitions as a repository author. Ownership
// belongs to the review checklist; it never removes shared nodes from a trace.
export function authoredGroups(definitions, manifest, readSource) {
    if (!Array.isArray(definitions) || !definitions.length) throw Error('Missing authored flows')
    const paths = new Set(manifest)
    const owned = new Set()
    const groups = definitions.map((def) => {
        const title = textField(def.title, 'flow title')
        const graph = resolveDiagramGraph(def, readSource, paths)
        const steps = []
        let touchesComparison = false
        for (const step of def.steps) {
            const files = []
            const candidates = [step.file, ...(step.review?.files ?? [])]
            for (const anchor of step.anchors)
                for (const item of anchor.related ?? []) candidates.push(item.file)
            for (const path of candidates) {
                if (path !== step.file && !paths.has(path)) throw Error('Unknown supporting change: ' + path)
                if (!paths.has(path)) continue
                touchesComparison = true
                if (!owned.has(path)) {
                    owned.add(path)
                    files.push(path)
                }
            }
            if (files.length)
                steps.push({ node: step.id, purpose: step.title ?? step.id, files })
        }
        if (!touchesComparison) throw Error('Flow has no changed source or supporting file: ' + title)
        const description = typeof def.description === 'string' ? def.description.trim() : ''
        return { title, ...(description ? { description } : {}), steps, graph }
    })
    const missing = manifest.filter((path) => !owned.has(path))
    if (missing.length) groups.push({ title: 'Unassigned changes',
        steps: [{ purpose: 'Review remaining files', files: missing }] })
    return groups
}

// Join changed JS/TS modules through relative imports observed in their Git blobs.
// Match specs to a sibling implementation. Isolated files share a repository area.
function infer(files, repo, append) {
    const byModule = new Map()
    const parent = new Map(files.map((f) => [f, f]))
    const key = (p) => p.replace(/\.[cm]?[jt]sx?$/, '')
    for (const f of files)
        for (const p of [f.path, f.old]) {
            if (/\.[cm]?[jt]sx?$/.test(p)) byModule.set(key(p), f)
        }
    function root(f) {
        while (f !== parent.get(f)) {
            parent.set(f, parent.get(parent.get(f)))
            f = parent.get(f)
        }
        return f
    }
    function link(f, other) {
        if (other) parent.set(root(f), root(other))
    }
    const modules = files.filter((f) => byModule.has(key(f.path)))
    const batch = (option, ids) =>
        execFileSync('git', ['-C', repo, 'cat-file', option], {
            input: ids.join('\n') + '\n',
            windowsHide: true,
            maxBuffer: 16 * 1024 * 1024,
        })
    const sizes = modules.length
        ? batch(
              '--batch-check=%(objectsize)',
              modules.map((f) => f.blob),
          )
              .toString()
              .trim()
              .split('\n')
        : []
    const readable = modules.filter((_, i) => Number(sizes[i]) <= 512 * 1024)
    for (let i = 0; i < readable.length; i += 16) {
        const chunk = readable.slice(i, i + 16)
        const bytes = batch(
            '--batch',
            chunk.map((f) => f.blob),
        )
        let offset = 0
        for (const f of chunk) {
            const end = bytes.indexOf(10, offset)
            const size = Number(bytes.toString('ascii', offset, end).split(' ')[2])
            const body = bytes.toString('utf8', end + 1, end + 1 + size)
            offset = end + size + 2
            connect(f, body)
        }
    }
    function connect(f, body) {
        const module = key(f.path)
        link(f, byModule.get(module.replace(/\.(?:test|spec)$/, '')))
        if (stem(f.path) === 'index') return
        for (const ref of body.matchAll(
            /(?:\bfrom\s*|\bimport\s*(?:\(\s*)?|\brequire\s*\(\s*)['"](\.\.?\/[^'"]+)['"]/g,
        )) {
            const target = key(posix.join(posix.dirname(f.path), ref[1]))
            if (posix.basename(target) !== 'index') link(f, byModule.get(target))
        }
    }
    const components = new Map()
    for (const f of files) {
        const id = root(f)
        if (!components.has(id)) components.set(id, [])
        components.get(id).push(f)
    }
    const areas = new Map()
    function emit(title, members) {
        const steps = new Map()
        for (const f of members) {
            const purpose = role(f.path)
            if (!steps.has(purpose)) steps.set(purpose, [])
            steps.get(purpose).push(f.path)
        }
        const order = [
            'Receive the request',
            'Coordinate the operation',
            'Define the data contract',
            'Read or persist data',
            'Implementation and supporting changes',
            'Present the result',
            'Localize the result',
            'Verify behavior',
            'Document the behavior',
        ]
        append(
            title,
            order
                .filter((p) => steps.has(p))
                .map((purpose) => ({ purpose, files: steps.get(purpose).sort(cmp) })),
        )
    }
    for (const members of components.values()) {
        if (members.length > 1) {
            const entry =
                members.find((f) => role(f.path) === 'Receive the request') ||
                members.find((f) => !test.test('/' + f.path)) ||
                members[0]
            emit(words(stem(entry.path)) + ' · related modules', members)
        } else {
            const f = members[0]
            const name = area(f.path)
            if (!areas.has(name)) areas.set(name, [])
            areas.get(name).push(f)
        }
    }
    for (const name of [...areas.keys()].sort(cmp)) emit(name + ' · other changes', areas.get(name))
}
