import {useCallback, useMemo, useRef, useState} from 'react'
import axios from 'axios'
import {listPublicPictures, unlockPublicShare} from '@/api/publicShares'

/** The visitor closed the password prompt. */
export class UnlockCancelled extends Error {
    constructor() {
        super('This share needs its password again.')
    }
}

/** Runs `call` with the current unlock JWT, asking for the password again if the share is locked. */
export type WithSession = <T>(call: (session: string | null) => Promise<T>) => Promise<T>

interface Prompt {
    renewed: Promise<string>
    resolve: (session: string) => void
    reject: (reason: Error) => void
}

function openPrompt(): Prompt {
    const prompt = {} as Prompt
    prompt.renewed = new Promise((resolve, reject) => Object.assign(prompt, {resolve, reject}))
    return prompt
}

const statusOf = (e: unknown) => (axios.isAxiosError(e) ? e.response?.status : undefined)

/** Convert goes through the visitor's own backend, whose `401`/`403` can have other causes, so the
 *  owner's backend settles whether the unlock is at fault. */
async function isLocked(e: unknown, backendUrl: string, token: string, sessionJwt: string | null): Promise<boolean> {
    if (![401, 403].includes(statusOf(e) ?? 0)) return false
    return listPublicPictures(backendUrl, token, {page: 1, page_size: 1, sessionJwt})
        .then(() => false, (probe) => statusOf(probe) === 401)
}

/** The unlock JWT of a password-gated share (feature 27 §6): short-lived, renewed in place. */
export function useUnlockSession(backendUrl: string | undefined, token: string) {
    // Per tab, so it survives signing in or registering.
    const key = `pubshare:${token}`
    const [session, setSession] = useState(() => sessionStorage.getItem(key))
    const [prompting, setPrompting] = useState(false)
    const latest = useRef(session)
    const prompt = useRef<Prompt | null>(null)

    const unlock = useCallback(async (password: string) => {
        const jwt = await unlockPublicShare(backendUrl!, token, password)
        sessionStorage.setItem(key, jwt)
        latest.current = jwt
        setSession(jwt)
        prompt.current?.resolve(jwt)
        prompt.current = null
        setPrompting(false)
    }, [backendUrl, token, key])

    const cancel = useCallback(() => {
        prompt.current?.reject(new UnlockCancelled())
        prompt.current = null
        setPrompting(false)
    }, [])

    const withSession = useCallback<WithSession>(async (call) => {
        const used = latest.current
        try {
            return await call(used)
        } catch (e) {
            if (!(await isLocked(e, backendUrl!, token, used))) throw e
        }
        // Renewed meanwhile by a concurrent call, or by the prompt they all share.
        if (latest.current !== used) return call(latest.current)
        if (!prompt.current) {
            prompt.current = openPrompt()
            setPrompting(true)
        }
        return call(await prompt.current.renewed)
    }, [backendUrl, token])

    return useMemo(
        () => ({session, prompting, unlock, cancel, withSession}),
        [session, prompting, unlock, cancel, withSession],
    )
}
