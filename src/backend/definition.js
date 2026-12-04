// Run the trusted compiler as a library. Review files are only read as data.
const fs = require("node:fs");
const path = require("node:path");
const [compiler, manifestList, relativeFile, line, column] = process.argv.slice(1);
const library = fs.realpathSync.native(compiler);
const ts = require(library);
const root = fs.realpathSync.native(process.cwd());
const sdk = path.dirname(library);
const file = path.resolve(root, relativeFile);

function inside(folder, fileName) {
    const relative = path.relative(folder, fileName);
    return !path.isAbsolute(relative) && relative !== ".." && !relative.startsWith(".." + path.sep);
}

function readable(fileName) {
    try {
        const real = fs.realpathSync.native(fileName);
        return inside(root, real) || inside(sdk, real);
    } catch {
        return false;
    }
}

const sys = {
    ...ts.sys,
    fileExists: name => ts.sys.fileExists(name) && readable(name),
    readFile: name => readable(name) ? ts.sys.readFile(name) : undefined,
};
const config = ts.findConfigFile(path.dirname(file), sys.fileExists) ??
    [ "tsconfig.base.json", "jsconfig.json" ].map(name => path.join(root, name)).find(sys.fileExists);
const parsed = config ? ts.getParsedCommandLineOfConfigFile(config, {}, {
    ...sys, readDirectory: () => [], onUnRecoverableConfigFileDiagnostic: () => {},
}) : undefined;
const options = {
    target: ts.ScriptTarget.ESNext,
    module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    jsx: ts.JsxEmit.Preserve,
    ...parsed?.options,
    allowJs: true,
    noEmit: true,
};

let packages;
function workspacePackage(name) {
    if (!packages) {
        packages = new Map();
        for (const relative of JSON.parse(fs.readFileSync(manifestList, "utf8"))) {
            const manifest = path.resolve(root, relative);
            try {
                const pkg = JSON.parse(sys.readFile(manifest));
                if (typeof pkg.name === "string") packages.set(pkg.name, { ...pkg, folder: path.dirname(manifest) });
            } catch {
                // Ignore invalid manifests and continue resolving the imported package.
            }
        }
    }
    return packages.get(name);
}

function exportTargets(value) {
    if (typeof value === "string") return [value];
    if (Array.isArray(value)) return value.flatMap(exportTargets);
    if (!value || typeof value !== "object") return [];
    return ["types", "source", "import", "require", "default"].flatMap(key => exportTargets(value[key]));
}

function workspaceModule(name, containingFile) {
    if (name.startsWith(".") || path.isAbsolute(name)) return undefined;
    const parts = name.split("/");
    const packageName = parts.splice(0, name.startsWith("@") ? 2 : 1).join("/");
    const pkg = workspacePackage(packageName);
    if (!pkg) return undefined;
    const key = parts.length ? "./" + parts.join("/") : ".";
    let targets = exportTargets(pkg.exports?.[key] ?? (key === "." ? pkg.exports : undefined));
    if (!targets.length && pkg.exports && typeof pkg.exports === "object") {
        for (const [pattern, target] of Object.entries(pkg.exports)) {
            const index = pattern.indexOf("*");
            if (index < 0) continue;
            const prefix = pattern.slice(0, index);
            const suffix = pattern.slice(index + 1);
            if (key.startsWith(prefix) && key.endsWith(suffix)) {
                targets = exportTargets(target).map(value => value.replace("*", key.slice(prefix.length, key.length - suffix.length)));
                break;
            }
        }
    }
    if (!targets.length && !pkg.exports) {
        targets = key === "." ? [pkg.types, pkg.module, pkg.main, "./src/index.ts"] : [key];
    }
    for (const target of targets) {
        if (typeof target !== "string") continue;
        const absolute = path.resolve(pkg.folder, target);
        if (!inside(pkg.folder, absolute)) continue;
        const resolved = ts.resolveModuleName(absolute, containingFile, options, sys).resolvedModule;
        if (resolved) return { ...resolved, resolvedUsingTsExtension: false };
    }
    return undefined;
}

const cache = ts.createModuleResolutionCache(root, name => ts.sys.useCaseSensitiveFileNames ? name : name.toLowerCase(), options);
const service = ts.createLanguageService({
    ...sys,
    useCaseSensitiveFileNames: () => ts.sys.useCaseSensitiveFileNames,
    getCompilationSettings: () => options,
    getScriptFileNames: () => [file],
    getScriptVersion: () => "0",
    getScriptSnapshot: name => {
        const text = sys.readFile(name);
        return text === undefined ? undefined : ts.ScriptSnapshot.fromString(text);
    },
    getDefaultLibFileName: opts => ts.getDefaultLibFilePath(opts),
    getCurrentDirectory: () => root,
    resolveModuleNames: (names, containingFile) => names.map(name =>
        ts.resolveModuleName(name, containingFile, options, sys, cache).resolvedModule ??
        workspaceModule(name, containingFile)),
});

const program = service.getProgram();
const source = program?.getSourceFile(file);
let found = null;
if (source) {
    const starts = source.getLineStarts();
    const start = starts[Number(line) - 1];
    const end = starts[Number(line)] ?? source.text.length;
    const offset = start + Number(column) - 1;
    if (Number.isFinite(offset) && start <= offset && offset < end) {
        for (const definition of service.getDefinitionAtPosition(file, offset) ?? []) {
            const target = program.getSourceFile(definition.fileName);
            if (!target || !inside(root, target.fileName)) continue;
            const point = target.getLineAndCharacterOfPosition(definition.textSpan.start);
            found = { name: definition.name, path: path.relative(root, target.fileName).split(path.sep).join("/"),
                line: point.line + 1, column: point.character + 1 };
            break;
        }
    }
}
process.stdout.write(JSON.stringify(found));
