import { workCounters } from '@renderer/workCounters'

export interface WorkCounts {
  contentBuilds: number
  previewEntriesSwept: number
  deltaArraySteps: number
  lengthMapAllocations: number
}

/** Module-private counter reader for the streaming work tests (design D10). */
export function readWorkCounts(): WorkCounts {
  return {
    contentBuilds: workCounters.contentBuilds,
    previewEntriesSwept: workCounters.previewEntriesSwept,
    deltaArraySteps: workCounters.deltaArraySteps,
    lengthMapAllocations: workCounters.lengthMapAllocations,
  }
}

export function resetWorkCounts(): void {
  workCounters.contentBuilds = 0
  workCounters.previewEntriesSwept = 0
  workCounters.deltaArraySteps = 0
  workCounters.lengthMapAllocations = 0
}
