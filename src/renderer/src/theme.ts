import { useSyncExternalStore } from 'react'

export type ThemePreference = 'system' | 'light' | 'dark'
export type ThemePalette = 'light' | 'dark'

export const THEME_LABELS: Record<ThemePreference, string> = {
  system: 'System',
  light: 'Light',
  dark: 'Dark',
}

const STORAGE_KEY = 'hermes.theme'
const PREFERENCES: readonly string[] = ['system', 'light', 'dark']
const listeners = new Set<() => void>()

function storage(): Storage | null {
  try {
    return typeof window === 'undefined' ? null : window.localStorage
  } catch {
    return null
  }
}

export function normalizePreference(stored: string | null): ThemePreference {
  return PREFERENCES.includes(stored ?? '') ? (stored as ThemePreference) : 'system'
}

let preference: ThemePreference = normalizePreference(storage()?.getItem(STORAGE_KEY) ?? null)

function systemPalette(): ThemePalette {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return 'dark'
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
}

function effectivePalette(): ThemePalette {
  return preference === 'system' ? systemPalette() : preference
}

function apply(): void {
  if (typeof document === 'undefined') return
  document.documentElement.dataset.theme = preference
  document.documentElement.dataset.palette = effectivePalette()
}

export function setPreference(next: ThemePreference): void {
  preference = normalizePreference(next)
  try {
    storage()?.setItem(STORAGE_KEY, preference)
  } catch {
    // A full or disabled storage must not break theme changes.
  }
  apply()
  for (const listener of listeners) listener()
}

export function subscribeTheme(listener: () => void): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export function useTheme(): ThemePreference {
  return useSyncExternalStore(subscribeTheme, () => preference, () => 'system')
}

if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
  window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => {
    if (preference === 'system') {
      apply()
      for (const listener of listeners) listener()
    }
  })
}

apply()
