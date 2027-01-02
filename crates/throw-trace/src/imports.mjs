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
const compiler = require.resolve('typescript', { paths })
const ts = require(compiler)
const hash = value => createHash('sha256').update(JSON.stringify(value)).digest('hex')
const key = file => relative(process.cwd(), file)
const inputs = {
  entries: files.map(key), server, files: Object.create(null),
  file_probes: Object.create(null), directory_probes: Object.create(null),
  listings: Object.create(null), realpaths: Object.create(null),
}
let complete = true
const pathKey = path => key(resolve(path)) || '.'
const contents = new Map()
function read(path) {
  const name = pathKey(path)
  if (contents.has(name)) return contents.get(name)
  const bytes = readFileSync(path)
  contents.set(name, bytes)
  inputs.files[name] = createHash('sha256').update(bytes).digest('hex')
  return bytes
}
read(server)
read(compiler)
contents.delete(pathKey(compiler))
inputs.realpaths[pathKey(server)] = pathKey(realpathSync(server))

function entries(path) {
  if (!ts.sys.getAccessibleFileSystemEntries) {
    complete = false
    return { directories: ts.sys.getDirectories(path) }
  }
  const listing = ts.sys.getAccessibleFileSystemEntries(path)
  const name = pathKey(path)
  inputs.listings[name] = [
    ...listing.files.map(file => 'f:' + file),
    ...listing.directories.filter(dir => name !== '.' || dir !== '.throw-trace').map(dir => 'd:' + dir),
  ].sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)))
  return listing
}

// A failed lookup is also an input: a new file can shadow the previous resolution.
const sys = {
  ...ts.sys,
  fileExists(path) {
    const exists = ts.sys.fileExists(path)
    inputs.file_probes[pathKey(path)] = exists
    return exists
  },
  directoryExists(path) {
    const exists = ts.sys.directoryExists(path)
    inputs.directory_probes[pathKey(path)] = exists
    return exists
  },
  realpath(path) {
    const target = ts.sys.realpath(path)
    if (ts.sys.fileExists(path) || ts.sys.directoryExists(path)) {
      inputs.realpaths[pathKey(path)] = pathKey(target)
    }
    return target
  },
  readFile(path) {
    if (!sys.fileExists(path)) return undefined
    const bytes = read(path)
    if (bytes[0] === 0xff || bytes[0] === 0xfe) return ts.sys.readFile(path)
    return bytes.toString('utf8').replace(/^\uFEFF/, '')
  },
  getDirectories(path) {
    return sys.directoryExists(path) ? entries(path).directories : []
  },
  readDirectory(path, extensions, excludes, includes, depth) {
    if (!ts.matchFiles || !ts.sys.getAccessibleFileSystemEntries) {
      complete = false
      return ts.sys.readDirectory(path, extensions, excludes, includes, depth)
    }
    return ts.matchFiles(path, extensions, excludes, includes, sys.useCaseSensitiveFileNames,
      process.cwd(), depth, entries, sys.realpath)
  },
}
const projects = new Map()
const graph = new Map()
const manifests = new Map()

function packageScope(file) {
  const manifest = ts.findConfigFile(dirname(file), sys.fileExists, 'package.json')
  if (!manifest) return null
  if (!manifests.has(manifest)) {
    manifests.set(manifest, hash([key(manifest), sys.readFile(manifest)]))
  }
  return manifests.get(manifest)
}

const roots = new Set(files)
const local = file => !file.replaceAll('\\', '/').includes('/node_modules/')

function project(file) {
  const config = ts.findConfigFile(dirname(file), sys.fileExists)
    ?? ts.findConfigFile(dirname(file), sys.fileExists, 'jsconfig.json')
  if (projects.has(config)) return projects.get(config)
  const configInputs = new Map()
  const host = {
    ...sys,
    readFile(path) {
      const text = sys.readFile(path)
      configInputs.set(key(path), hash(text ?? null))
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
    const source = sys.readFile(path)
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
    fingerprint: hash([...configInputs]),
    cache: ts.createModuleResolutionCache(process.cwd(), x => x, options),
  }
  projects.set(config, result)
  return result
}

const pending = new Set(files)
for (const file of pending) {
  const text = read(file).toString('utf8')
  const { options, globals, fingerprint, cache } = project(file)
  const info = ts.preProcessFile(text, true, true)
  const edges = new Set(info.referencedFiles.map(ref => resolve(dirname(file), ref.fileName)))
  for (const ref of info.typeReferenceDirectives) {
    const type = ts.resolveTypeReferenceDirective(ref.fileName, file, options, sys)
    if (type.resolvedTypeReferenceDirective) edges.add(type.resolvedTypeReferenceDirective.resolvedFileName)
  }
  for (const ref of info.importedFiles) {
    const modes = options.moduleResolution === ts.ModuleResolutionKind.NodeNext ||
      options.moduleResolution === ts.ModuleResolutionKind.Node16
      ? [ts.ModuleKind.ESNext, ts.ModuleKind.CommonJS] : [undefined]
    for (const mode of modes) {
      const result = ts.resolveModuleName(ref.fileName, file, options, sys, cache, undefined, mode)
      if (result.resolvedModule) edges.add(result.resolvedModule.resolvedFileName)
    }
  }
  if (local(file)) {
    roots.add(file)
    for (const path of globals) edges.add(path)
  }
  for (const path of edges) if (sys.fileExists(path)) pending.add(path)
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
process.stdout.write(JSON.stringify({ scopes, inputs: complete ? inputs : null }))
