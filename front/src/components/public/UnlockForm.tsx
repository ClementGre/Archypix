import {type FormEvent, useState} from 'react'
import {Loader2} from 'lucide-react'
import {apiErrorMessage, errorStatus} from '@/api/client'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {NOT_A_LOGIN} from '@/lib/constants'

/** The share password, asked on the landing gate and again when an unlock expires. */
export function UnlockForm({onUnlock}: { onUnlock: (password: string) => Promise<void> }) {
    const [password, setPassword] = useState('')
    const [error, setError] = useState<string | null>(null)
    const [busy, setBusy] = useState(false)

    const submit = async (e: FormEvent) => {
        e.preventDefault()
        setBusy(true)
        setError(null)
        try {
            await onUnlock(password)
        } catch (err) {
            setError(errorStatus(err) === 429
                ? 'Too many wrong passwords. Try again in a few minutes.'
                : apiErrorMessage(err, 'Incorrect password'))
        } finally {
            setBusy(false)
        }
    }

    return (
        <form onSubmit={submit}>
            <Input
                type="password"
                name="share-password"
                {...NOT_A_LOGIN}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder="Password"
                aria-label="Share password"
                autoFocus
            />
            {error && <p className="mt-2 text-sm text-destructive">{error}</p>}
            <Button type="submit" className="mt-4 w-full" disabled={busy || !password}>
                {busy && <Loader2 className="mr-2 h-4 w-4 animate-spin"/>}
                Unlock
            </Button>
        </form>
    )
}
