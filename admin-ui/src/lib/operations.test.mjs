import test from 'node:test'
import assert from 'node:assert/strict'
import { analyzeCatalog, catalogChanges } from './model-catalog.ts'
import { reportWindow } from './report-period.ts'

test('preview limits model counts to fresh, enabled rows of the selected group', () => {
  const row = { groups: ['development'], cooling: false, disabled: false, stale: false, models: ['one', 'one'] }
  const rows = [row, { ...row, models: ['one','two'] }, { ...row, groups: ['other'] },
    { ...row, disabled: true }, { ...row, cooling: true }, { ...row, stale: true }, { ...row, models: null }]
  const result = analyzeCatalog(rows, 'development')
  assert.deepEqual(result.models, [['one', 2], ['two', 1]])
  assert.equal(result.unknown, 2)
  assert.equal(result.usable, 2)
  assert.deepEqual(analyzeCatalog(rows, 'unassigned').models, [])
  assert.deepEqual(analyzeCatalog(rows, 'development', true).models, [])
})

test('preview separates stale and failed catalogs without counting other groups or duplicate IDs', () => {
  const row = { groups: ['a'], models: ['one'] }
  const failed = { ...row, refreshFailed: true, previousIds: ['old', 'old', 'one'], models: ['one', 'two'] }
  const result = analyzeCatalog([row, failed, { ...row, stale: true, models: ['three'] },
    { ...row, stale: true, groups: ['b'], models: ['hidden'] }], 'a')
  assert.deepEqual(result.fallbackOnly, ['three', 'two'])
  assert.deepEqual(result.models, [['one', 1]])
  assert.deepEqual(catalogChanges(failed), { added: ['two'], removed: ['old'] })
  assert.equal(catalogChanges(row), null)
  assert.deepEqual(catalogChanges({ ...row, previousIds: [] }), { added: ['one'], removed: [] })
})

test('report dates cover calendar months including leap day and reject invalid dates', () => {
  assert.deepEqual(reportWindow('2024-02-20', true), {startDate: '2024-02-01', endDate: '2024-02-29', granularity: 'day'})
  assert.equal(reportWindow('2026-02-29', false), null)
  assert.equal(reportWindow('2026-12-25', true).endDate, '2026-12-31')
  assert.equal(reportWindow('2026-12-25', false).startDate, '2026-12-25')
})
