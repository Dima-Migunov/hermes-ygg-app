// Test-only work counters (design D10). Streaming tests assert that these stay
// flat as a simulated stream grows, so no test depends on wall-clock timing.
// Production code increments them; nothing reads them outside tests.
export const workCounters = {
  /** Times the assistant content array was actually rebuilt from scratch. */
  contentBuilds: 0,
  /** Preview entries examined by the `withPreviews` cleanup sweep. */
  previewEntriesSwept: 0,
  /** Message-array update steps performed by `prompt/delta`. */
  deltaArraySteps: 0,
  /** Fresh length maps allocated by the transcript scroll tracker. */
  lengthMapAllocations: 0,
}
