import {type QueryClient, useMutation, useQuery, useQueryClient} from '@tanstack/react-query'
import {editStarter, getStarter} from '@/api/settings'
import {listServices} from '@/api/tagging'
import {listModels} from '@/api/grouping'
import {listHierarchies} from '@/api/hierarchies'
import {listAllTags} from '@/api/tags'
import {queryKeys} from '@/lib/constants'
import {invalidatePicturesAndTags} from '@/lib/invalidation'

/** Under `['settings']`, so a faces toggle also refreshes which pieces are addable. */
const STARTER_KEY = [...queryKeys.settings(), 'starter'] as const

export function useStarter(enabled = true) {
    return useQuery({queryKey: STARTER_KEY, queryFn: getStarter, enabled})
}

/** Refetch what a starter edit changes (feature 41 §3.1): the tour waits on it, so it reports each
 *  settled step to drive a progress bar. */
export async function refreshAfterStarter(qc: QueryClient, onStep?: (done: number, total: number) => void) {
    invalidatePicturesAndTags(qc)
    const steps: Promise<unknown>[] = [
        qc.fetchQuery({queryKey: queryKeys.tags(), queryFn: listAllTags, staleTime: 0}),
        qc.fetchQuery({queryKey: queryKeys.taggingServices(), queryFn: listServices, staleTime: 0}),
        qc.fetchQuery({queryKey: queryKeys.groupingModels(), queryFn: listModels, staleTime: 0}),
        qc.fetchQuery({queryKey: queryKeys.hierarchies(), queryFn: listHierarchies, staleTime: 0}),
        qc.invalidateQueries({queryKey: ['tagging']}),
        qc.invalidateQueries({queryKey: ['grouping']}),
        qc.invalidateQueries({queryKey: ['hierarchies']}),
    ]
    let done = 0
    onStep?.(0, steps.length)
    await Promise.allSettled(steps.map((p) => p.finally(() => onStep?.(++done, steps.length))))
}

export function useEditStarter() {
    const qc = useQueryClient()
    return useMutation({
        mutationFn: editStarter,
        onSuccess: (states) => {
            qc.setQueryData(STARTER_KEY, states)
            void refreshAfterStarter(qc)
        },
    })
}
