export interface CatalogRow {
  id: number
  groups: string[]
  disabled: boolean
  cooling: boolean
  ageSecs: number | null
  stale: boolean
  models: string[] | null
}

export function analyzeCatalog(catalog: CatalogRow[], group?: string, disabled = false) {
  const rows = catalog.filter(row => !group || row.groups.includes(group))
  const counts = new Map<string, number>()
  let usable = 0
  let unknown = 0
  for (const row of rows) {
    if (disabled || row.disabled || row.cooling) continue
    if (row.stale || row.models === null) {
      unknown++
      continue
    }
    usable++
    for (const model of new Set(row.models)) counts.set(model, (counts.get(model) ?? 0) + 1)
  }
  const models = [...counts.entries()].sort(([a, n], [b, m]) => m - n || a.localeCompare(b))
  return { rows, models, usable, unknown }
}
