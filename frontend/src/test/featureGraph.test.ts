import ts from 'typescript';
import { describe, expect, it } from 'vitest';

const sources = import.meta.glob<string>(
  ['/src/**/*.{ts,tsx}', '!/src/**/*.{test,spec,bench}.{ts,tsx}', '!/src/**/*.d.ts', '!/src/test/**'],
  {
    query: '?raw',
    import: 'default',
    eager: true,
  },
);

const LARGEST_CYCLE = 36;
const FILES_IN_CYCLES = 36;

function join(from: string, spec: string): string | null {
  if (spec.startsWith('@/')) return `/src/${spec.slice(2)}`;
  if (!spec.startsWith('.')) return null;
  return new URL(spec, `file://${from}`).pathname.replace(/\/$/, '');
}

function resolve(from: string, spec: string): string | null {
  const base = join(from, spec);
  if (!base) return null;
  const candidates = [base, `${base}.ts`, `${base}.tsx`, `${base}/index.ts`, `${base}/index.tsx`];
  return candidates.find((candidate) => candidate in sources) ?? null;
}

function isTypeOnlyExport(node: ts.ExportDeclaration): boolean {
  if (node.isTypeOnly) return true;
  const clause = node.exportClause;
  if (!clause || !ts.isNamedExports(clause)) return false;
  return clause.elements.length > 0 && clause.elements.every((element) => element.isTypeOnly);
}

function specifierOf(node: ts.Statement): ts.Expression | undefined {
  if (ts.isImportDeclaration(node)) return node.importClause?.isTypeOnly ? undefined : node.moduleSpecifier;
  if (ts.isExportDeclaration(node)) return isTypeOnlyExport(node) ? undefined : node.moduleSpecifier;
  return undefined;
}

function importsOf(file: string): string[] {
  return ts.createSourceFile(file, sources[file], ts.ScriptTarget.Latest).statements.flatMap((node) => {
    const specifier = specifierOf(node);
    if (!specifier || !ts.isStringLiteralLike(specifier)) return [];
    return resolve(file, specifier.text) ?? [];
  });
}

function cyclesIn(graph: Map<string, string[]>): string[][] {
  const order = new Map<string, number>();
  const low = new Map<string, number>();
  const stack: string[] = [];
  const open = new Set<string>();
  const cycles: string[][] = [];
  const visit = (file: string) => {
    order.set(file, order.size);
    low.set(file, order.get(file)!);
    stack.push(file);
    open.add(file);
    for (const next of graph.get(file)!) {
      if (!order.has(next)) {
        visit(next);
        low.set(file, Math.min(low.get(file)!, low.get(next)!));
      } else if (open.has(next)) {
        low.set(file, Math.min(low.get(file)!, order.get(next)!));
      }
    }
    if (low.get(file) !== order.get(file)) return;
    const members = stack.splice(stack.indexOf(file));
    members.forEach((member) => open.delete(member));
    if (members.length > 1) cycles.push(members.sort());
  };
  for (const file of graph.keys()) if (!order.has(file)) visit(file);
  return cycles.sort((a, b) => b.length - a.length);
}

const graph = new Map(Object.keys(sources).map((file) => [file, importsOf(file)]));
const cycles = cyclesIn(graph);
const entryFiles = Object.keys(sources).filter((file) =>
  /^\/src\/features\/[^/]+\/(data|context)\.ts$/.test(file),
);

function chainToOwnComponent(entry: string): string[] | undefined {
  const feature = entry.slice(0, entry.lastIndexOf('/') + 1);
  const chains = new Map([[entry, [entry]]]);
  for (const [file, chain] of chains) {
    if (file.startsWith(feature) && file.endsWith('.tsx')) return chain;
    for (const next of graph.get(file)!) if (!chains.has(next)) chains.set(next, [...chain, next]);
  }
  return undefined;
}

const describeCycles = () => cycles.map((cycle) => cycle.join('\n  ')).join('\n\n  ');

describe('feature import graph', () => {
  it('resolves imports between source files', () => {
    expect(entryFiles).toEqual(
      expect.arrayContaining([
        '/src/features/channel/context.ts',
        '/src/features/channel/data.ts',
        '/src/features/workspace/data.ts',
      ]),
    );
    expect(graph.get('/src/features/channel/data.ts')).toContain('/src/features/channel/channelName.ts');
    expect(graph.get('/src/features/lists/useLists.ts')).toContain('/src/features/channel/context.ts');
  });

  it('keeps each data and context entry out of the cycle of its feature index', () => {
    const joined = entryFiles.filter((entry) => {
      const index = entry.replace(/(data|context)\.ts$/, 'index.ts');
      return cycles.some((cycle) => cycle.includes(entry) && cycle.includes(index));
    });
    expect(
      joined,
      `These entries reach their own feature index again. Find the module behind the entry that imports a feature index and import from that feature's data or context entry there.\n  ${describeCycles()}`,
    ).toEqual([]);
  });

  it('keeps the components of a feature out of its data and context entries', () => {
    const leaks = entryFiles.flatMap((entry) => {
      const chain = chainToOwnComponent(entry);
      return chain ? [`${entry} loads ${chain.at(-1)} through\n  ${chain.join('\n  -> ')}`] : [];
    });
    expect(
      leaks,
      'A data or context entry loads a component of its own feature. Move the export behind this chain to the feature index, or cut the chain.',
    ).toEqual([]);
  });

  it('keeps the import cycles at their recorded size', () => {
    const largest = cycles[0]?.length ?? 0;
    const total = cycles.flat().length;
    const advice =
      largest > LARGEST_CYCLE || total > FILES_IN_CYCLES
        ? `The import cycles grew. Import data-only symbols from @/features/<name>/data or /context, or load the component lazily.\n  ${describeCycles()}`
        : `The import cycles shrank. Set LARGEST_CYCLE to ${largest} and FILES_IN_CYCLES to ${total} in this file.`;
    expect({ largest, total }, advice).toEqual({ largest: LARGEST_CYCLE, total: FILES_IN_CYCLES });
  });
});
