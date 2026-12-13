import {useQuery} from '@tanstack/react-query'
import {getInfoAt} from '@/api/resolve'
import {queryKeys} from '@/lib/constants'

const DEMO_POLL_MS = 30_000

/** `/archypix-resolver/info` at `origin` (versions, demo status); a refreshing demo is polled until
 *  `ready` (feature 42 §8.3). */
export function useInstanceInfo(origin: string | null | undefined) {
    return useQuery({
        queryKey: queryKeys.instanceInfo(origin ?? ''),
        queryFn: () => getInfoAt(origin!),
        enabled: !!origin,
        staleTime: 5 * 60_000,
        retry: false,
        refetchInterval: (q) => {
            const demo = q.state.data?.demo
            return demo && demo.status !== 'ready' && demo.status !== 'failed' ? DEMO_POLL_MS : false
        },
    })
}
