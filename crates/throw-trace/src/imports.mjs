import { createHash } from 'node:crypto'
import { readFileSync, realpathSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, relative, resolve } from 'node:path'

const require = createRequire(import.meta.url)
const { files, server } = JSON.parse(readFileSync(0, 'utf8'))
const bin = dirname(realpathSync(server))
const paths = [bin, join(bin, '..', 'lib')]
// pnpm's global executable is a shell shim, not a symlink to the compiler.
if (process.env.PNPM_HOME === bin) {
  const { execFileSync } = await import('node:child_process')
  const root = execFileSync('pnpm', ['root', '-g'], { encoding: 'utf8' }).trim()
  paths.push(root, join(root, '..', '.pnpm'))
}
const ts = require(require.resolve('typescript', { paths }))
const hash = value => createHash('sha256').update(JSON.stringify(value)).digest('hex')
const key = file => relative(process.cwd(), file)
const projects = new Map()
const graph = new Map()
const manifests = new Map()

function packageScope(file) {
  const manifest = ts.findConfigFile(dirname(file), ts.sys.fileExists, 'package.json')
  if (!manifest) return null
  if (!manifests.has(manifest)) {
    manifests.set(manifest, hash([key(manifest), ts.sys.readFile(manifest)]))
  }
  return manifests.get(manifest)
}

const roots = new Set(files)
const local = file => !file.replaceAll('\\', '/').includes('/node_modules/')

function project(file) {
  const config = ts.findConfigFile(dirname(file), ts.sys.fileExists)
    ?? ts.findConfigFile(dirname(file), ts.sys.fileExists, 'jsconfig.json')
  if (projects.has(config)) return projects.get(config)
  const inputs = new Map()
  const host = {
    ...ts.sys,
    readFile(path) {
      const text = ts.sys.readFile(path)
      inputs.set(key(path), hash(text ?? null))
      return text
    },
    onUnRecoverableConfigFileDiagnostic(error) { throw Error(error.messageText) },
  }
  const parsed = config && ts.getParsedCommandLineOfConfigFile(config, {}, host)
  const options = parsed?.options ?? { moduleResolution: ts.ModuleResolutionKind.Node10 }
  for (const ref of parsed?.projectReferences ?? []) {
    host.readFile(ts.resolveProjectReferencePath(ref))
  }
  const globals = parsed?.fileNames.filter(path => {
    if (/\.d\.[cm]?ts$/.test(path)) return true
    const source = ts.sys.readFile(path)
    return source && (source.includes('declare global') ||
      !ts.isExternalModule(ts.createSourceFile(path, source, ts.ScriptTarget.Latest)))
  }) ?? []
  for (const name of ts.getAutomaticTypeDirectiveNames(options, host)) {
    const type = ts.resolveTypeReferenceDirective(name, config ?? file, options, host)
    if (type.resolvedTypeReferenceDirective) globals.push(type.resolvedTypeReferenceDirective.resolvedFileName)
  }
  const result = {
    options,
    globals,
    fingerprint: hash([...inputs]),
    cache: ts.createModuleResolutionCache(process.cwd(), x => x, options),
  }
  projects.set(config, result)
  return result
}

const pending = new Set(files)
for (const file of pending) {
  const text = readFileSync(file, 'utf8')
  const { options, globals, fingerprint, cache } = project(file)
  const info = ts.preProcessFile(text, true, true)
  const edges = new Set(info.referencedFiles.map(ref => resolve(dirname(file), ref.fileName)))
  for (const ref of info.typeReferenceDirectives) {
    const type = ts.resolveTypeReferenceDirective(ref.fileName, file, options, ts.sys)
    if (type.resolvedTypeReferenceDirective) edges.add(type.resolvedTypeReferenceDirective.resolvedFileName)
  }
  for (const ref of info.importedFiles) {
    const modes = options.moduleResolution === ts.ModuleResolutionKind.NodeNext ||
      options.moduleResolution === ts.ModuleResolutionKind.Node16
      ? [ts.ModuleKind.ESNext, ts.ModuleKind.CommonJS] : [undefined]
    for (const mode of modes) {
      const result = ts.resolveModuleName(ref.fileName, file, options, ts.sys, cache, undefined, mode)
      if (result.resolvedModule) edges.add(result.resolvedModule.resolvedFileName)
    }
  }
  if (local(file)) {
    roots.add(file)
    for (const path of globals) edges.add(path)
  }
  for (const path of edges) if (ts.sys.fileExists(path)) pending.add(path)
  const token = hash([key(file), text, fingerprint, packageScope(file), Array.from(edges, key)])
  graph.set(file, { edges, token })
}

// Visit each reachable file once even for cycles and diamond imports.
const scopes = {}
for (const file of roots) {
  const reachable = new Set([file])
  const tokens = []
  for (const path of reachable) {
    const node = graph.get(path)
    if (!node) continue
    tokens.push(node.token)
    for (const next of node.edges) reachable.add(next)
  }
  scopes[key(file)] = hash([ts.version, tokens.sort()])
}
process.stdout.write(JSON.stringify(scopes))
