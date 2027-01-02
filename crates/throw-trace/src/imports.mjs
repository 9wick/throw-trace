import { createHash } from 'node:crypto'
import { readFileSync, realpathSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, relative, resolve } from 'node:path'

const require = createRequire(import.meta.url)
const { files, server, previous } = JSON.parse(readFileSync(0, 'utf8'))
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

const graph = {
  compiler: hash([ts.version, inputs.files[pathKey(compiler)], inputs.files[pathKey(server)]]),
  globals: Object.create(null),
  nodes: Object.create(null),
}
const prior = previous?.graph.compiler === graph.compiler ? previous : null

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

function affectsProject(path, source) {
  const file = ts.createSourceFile(path, source, ts.ScriptTarget.Latest)
  return !ts.isExternalModule(file) || file.statements.some(statement =>
    ts.isModuleDeclaration(statement) &&
    (ts.isStringLiteral(statement.name) || (statement.flags & ts.NodeFlags.GlobalAugmentation)))
}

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
    const name = pathKey(path)
    if (prior?.inputs.files[name] && Object.hasOwn(prior.graph.globals, name)) {
      inputs.files[name] = prior.inputs.files[name]
      graph.globals[name] = prior.graph.globals[name]
    } else {
      const source = sys.readFile(path)
      graph.globals[name] = !!source && affectsProject(path, source)
    }
    return graph.globals[name]
  }) ?? []
  for (const name of ts.getAutomaticTypeDirectiveNames(options, host)) {
    const type = ts.resolveTypeReferenceDirective(name, config ?? file, options, host)
    if (type.resolvedTypeReferenceDirective) globals.push(type.resolvedTypeReferenceDirective.resolvedFileName)
  }
  const result = {
    options,
    globals,
    fingerprint: hash([config && key(config), [...configInputs], globals.map(key)]),
  }
  projects.set(config, result)
  return result
}

// Module resolution caches must not hide probes made on behalf of another file.
function resolveNode(file, context, options, globals) {
  const dependencies = new Map()
  function observe(kind, path) {
    if (!dependencies.has(kind)) dependencies.set(kind, new Set())
    dependencies.get(kind).add(pathKey(path))
  }
  const host = {
    ...sys,
    fileExists(path) {
      observe('file_probes', path)
      return sys.fileExists(path)
    },
    directoryExists(path) {
      observe('directory_probes', path)
      return sys.directoryExists(path)
    },
    realpath(path) {
      const target = sys.realpath(path)
      if (Object.hasOwn(inputs.realpaths, pathKey(path))) observe('realpaths', path)
      return target
    },
    readFile(path) {
      observe('file_probes', path)
      const text = sys.readFile(path)
      if (text !== undefined) observe('files', path)
      return text
    },
    getDirectories(path) {
      observe('directory_probes', path)
      if (sys.directoryExists(path)) observe('listings', path)
      return sys.getDirectories(path)
    },
  }
  observe('files', file)
  const text = read(file).toString('utf8')
  const info = ts.preProcessFile(text, true, true)
  const edges = new Set(info.referencedFiles.map(ref => resolve(dirname(file), ref.fileName)))
  for (const ref of info.typeReferenceDirectives) {
    const type = ts.resolveTypeReferenceDirective(ref.fileName, file, options, host)
    if (type.resolvedTypeReferenceDirective) edges.add(type.resolvedTypeReferenceDirective.resolvedFileName)
  }
  for (const ref of info.importedFiles) {
    const modes = options.moduleResolution === ts.ModuleResolutionKind.NodeNext ||
      options.moduleResolution === ts.ModuleResolutionKind.Node16
      ? [ts.ModuleKind.ESNext, ts.ModuleKind.CommonJS] : [undefined]
    for (const mode of modes) {
      const result = ts.resolveModuleName(ref.fileName, file, options, host, undefined, undefined, mode)
      if (result.resolvedModule) edges.add(result.resolvedModule.resolvedFileName)
    }
  }
  if (local(file)) for (const path of globals) edges.add(path)
  const resolved = [...edges].filter(path => host.fileExists(path)).map(key)
  const observations = Object.fromEntries([...dependencies].map(([kind, paths]) => [kind, [...paths]]))
  const token = hash([key(file), inputs.files[key(file)], context, resolved])
  return { context, token, edges: resolved, observations }
}

function reuseNode(name, context) {
  const node = prior?.graph.nodes[name]
  if (!node || node.context !== context) return
  const groups = Object.entries(node.observations)
  for (const [kind, paths] of groups) {
    if (!paths.every(path => Object.hasOwn(prior.inputs[kind], path))) return
  }
  for (const [kind, paths] of groups) {
    for (const path of paths) inputs[kind][path] = prior.inputs[kind][path]
  }
  return node
}

const pending = new Set(files)
const dependents = new Map()
const changed = new Set()
for (const file of pending) {
  const name = key(file)
  if (local(file)) roots.add(file)
  const { options, globals, fingerprint } = project(file)
  const context = hash([graph.compiler, fingerprint, packageScope(file)])
  const node = reuseNode(name, context) ?? resolveNode(file, context, options, globals)
  graph.nodes[name] = node
  if (node.token !== prior?.graph.nodes[name]?.token) changed.add(name)
  for (const edge of node.edges) {
    pending.add(resolve(edge))
    if (!dependents.has(edge)) dependents.set(edge, [])
    dependents.get(edge).push(name)
  }
}

// A changed edge also changes its owner's token, including when a dependency disappears.
for (const name of changed) {
  for (const parent of dependents.get(name) ?? []) changed.add(parent)
}
const scopes = Object.create(null)
for (const file of roots) {
  const name = key(file)
  if (!changed.has(name) && prior?.scopes[name]) {
    scopes[name] = prior.scopes[name]
    continue
  }
  const reachable = new Set([name])
  const tokens = []
  for (const path of reachable) {
    const node = graph.nodes[path]
    tokens.push(node.token)
    for (const next of node.edges) reachable.add(next)
  }
  scopes[name] = hash([ts.version, tokens.sort()])
}
process.stdout.write(JSON.stringify({ graph, scopes, inputs: complete ? inputs : null }))
