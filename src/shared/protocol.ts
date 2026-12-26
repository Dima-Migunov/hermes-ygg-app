import type { SlashCommand } from 'hermes-app-common'

// The transport half of the protocol: connection identity, the Yggdrasil
// identity the operator allowlists, and the hello handshake. Everything else is
// the shared contract in `hermes-app-common`.

export interface ClientConfig {
  ticket: string | null
}

/** The local Yggdrasil identity the operator must allowlist on the host. */
export interface Identity {
  address: string
  publicKey: string
}

/** Server hello feature gating the managed-files exchanges. */
export const MANAGED_FILES_FEATURE = 'managed-files'

/** Mirrors the channel's managed-files bounds for renderer validation. */
export const MANAGED_FILE_PATH_MAX_BYTES = 4096
export const MANAGED_FILE_MAX_BYTES = 100 * 1024 * 1024
export const FILE_UPLOAD_CHUNK_BYTES = 1024 * 1024
export const MANAGED_FILE_LISTING_ENTRY_LIMIT = 1000

export interface HelloResponseFrame {
  type: 'hello'
  protocol: number
  features: string[]
  commands?: SlashCommand[]
}
