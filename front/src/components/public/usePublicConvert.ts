import {useMemo} from 'react'
import {saveCopyFromPublic, subscribeToPublic} from '@/api/publicShares'
import {usePublicShare} from '@/components/public/context'

/** What a signed-in visitor can take from a public share into their own account. */
export function usePublicConvert() {
    const {ownerUsername, globalDomain, token, withSession} = usePublicShare()
    return useMemo(() => {
        const target = (unlock_token: string | null) => ({
            owner_username: ownerUsername,
            owner_instance: globalDomain,
            token,
            unlock_token,
        })
        return {
            subscribe: () => withSession((session) => subscribeToPublic(target(session))),
            saveCopy: (picture_id: string) =>
                withSession((session) => saveCopyFromPublic({...target(session), picture_id})),
        }
    }, [ownerUsername, globalDomain, token, withSession])
}
