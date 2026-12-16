export function reportWindow(date: string, monthly: boolean) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) return null
  const [year, month, day] = date.split('-').map(Number)
  if (year < 1000 || month < 1 || month > 12 || day < 1) return null
  const last = new Date(Date.UTC(year, month, 0)).getUTCDate()
  if (day > last) return null
  const prefix = date.slice(0, 8)
  return {
    startDate: monthly ? prefix + '01' : date,
    endDate: monthly ? prefix + last : date,
    granularity: 'day' as const,
  }
}
