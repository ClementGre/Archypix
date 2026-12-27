import {useEffect, useRef} from 'react'
import {useQuery, useQueryClient} from '@tanstack/react-query'
import {errorStatus} from '@/api/client'
import {getActivity} from '@/api/settings'
import {queryKeys} from '@/lib/constants'
import {invalidatePictures, refreshPicturesAndTags} from '@/lib/invalidation'
import type {Activity} from '@/lib/types'

const pollEvery = (a: Activity | null | undefined) =>
    a && (a.tagging || a.metadata_writes || a.thumbnails) ? 5_000 : a?.analysis ? 30_000 : 60_000

/** The user's background work still waiting; null from a backend that doesn't report it. Mount it once:
 *  it also refreshes the page when a kind of work ends. */
export function useActivity(): Activity | null {
    const qc = useQueryClient()
    const {data = null} = useQuery<Activity | null>({
        queryKey: queryKeys.activity(),
        queryFn: () => getActivity().catch((e: unknown) => {
            if (errorStatus(e) === 404) return null
            throw e
        }),
        // null = no such endpoint: never asked again.
        enabled: (q) => q.state.data !== null,
        refetchInterval: (q) => pollEvery(q.state.data),
    })
    const before = useRef<Activity | null>(null)
    useEffect(() => {
        const prev = before.current
        before.current = data
        if (!prev || !data) return
        const ended = (k: keyof Activity) => prev[k] > 0 && data[k] === 0
        if (ended('tagging')) refreshPicturesAndTags(qc)
        else if (ended('thumbnails') || ended('metadata_writes')) invalidatePictures(qc)
    }, [data, qc])
    return data
}
