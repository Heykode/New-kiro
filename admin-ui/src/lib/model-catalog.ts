import type { AvailableModelItem } from '../types/api'

export interface CatalogRow {
  id: number
  groups: string[]
  disabled: boolean
  cooling: boolean
  ageSecs: number | null
  stale: boolean
  models: string[] | null
  previousIds?: string[] | null
  refreshFailed?: boolean
  details?: AvailableModelItem[]
}

export function catalogChanges(row: CatalogRow) {
  if (!row.previousIds || !row.models) return null
  const { leftOnly, rightOnly } = compareModelIds(row.models, row.previousIds)
  return { added: leftOnly, removed: rightOnly }
}

export function compareModelIds(left: string[], right: string[]) {
  const a = new Set(left)
  const b = new Set(right)
  return {
    leftOnly: [...a].filter(id => !b.has(id)),
    rightOnly: [...b].filter(id => !a.has(id)),
    common: [...a].filter(id => b.has(id)),
  }
}

export function analyzeCatalog(catalog: CatalogRow[], group?: string, disabled = false) {
  const rows = catalog.filter(row => !group || row.groups.includes(group))
  const counts = new Map<string, number>()
  const fallback = new Set<string>()
  let usable = 0
  let unknown = 0
  for (const row of rows) {
    if (disabled || row.disabled || row.cooling) continue
    if (row.stale || row.refreshFailed || row.models === null) {
      for (const model of row.models ?? []) fallback.add(model)
      unknown++
      continue
    }
    usable++
    for (const model of new Set(row.models)) counts.set(model, (counts.get(model) ?? 0) + 1)
  }
  const models = [...counts.entries()].sort(([a, n], [b, m]) => m - n || a.localeCompare(b))
  const fallbackOnly = [...fallback].filter(id => !counts.has(id)).sort()
  return { rows, models, usable, unknown, fallbackOnly }
}
