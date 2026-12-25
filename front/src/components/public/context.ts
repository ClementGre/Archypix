import {createContext, useContext} from 'react'
import type {PublicShareMeta} from '@/api/publicShares'
import type {WithSession} from '@/components/public/useUnlockSession'

/** Everything the public-share components need to talk to the owner backend. */
export interface PublicShareContext {
    backendUrl: string
    token: string
    ownerUsername: string
    globalDomain: string
    meta: PublicShareMeta
    withSession: WithSession
}

const Ctx = createContext<PublicShareContext | null>(null)

export const PublicShareProvider = Ctx.Provider

export function usePublicShare(): PublicShareContext {
    const ctx = useContext(Ctx)
    if (!ctx) throw new Error('usePublicShare must be used within a PublicShareProvider')
    return ctx
}
