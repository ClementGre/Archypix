import {type FormEvent, useState} from 'react'
import {KeyRound, Loader2} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {
    Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DialogTrigger,
} from '@/components/ui/dialog'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {CopyField} from '@/components/common/CopyField'
import {useRotateOperatorToken} from '@/hooks/useResolverAdmin'
import {operatorTokenError} from '@/api/resolverAdmin'
import {errorStatus} from '@/api/client'

/** Replaces the operator token against the current one, and shows the new one once (feature 43 §3.2). */
export function RotateOperatorToken({resolver}: { resolver: string }) {
    const rotate = useRotateOperatorToken()
    const [open, setOpen] = useState(false)
    const [current, setCurrent] = useState('')
    const token = rotate.data?.token

    const show = (next: boolean) => {
        setOpen(next)
        setCurrent('')
        rotate.reset()
    }
    const submit = (e: FormEvent) => {
        e.preventDefault()
        rotate.mutate(current.trim())
    }
    // Neither a request in flight nor the token, which cannot be shown again, is lost to a stray click or key.
    const keep = (e: Event) => {
        if (token || rotate.isPending) e.preventDefault()
    }

    return (
        <Dialog open={open} onOpenChange={(next) => !rotate.isPending && show(next)}>
            <DialogTrigger asChild>
                <Button variant="outline" size="sm" className="h-8 gap-1.5">
                    <KeyRound className="h-3.5 w-3.5"/> Rotate operator token
                </Button>
            </DialogTrigger>
            <DialogContent onInteractOutside={keep} onEscapeKeyDown={keep}>
                {token ? (
                    <>
                        <DialogHeader>
                            <DialogTitle>New operator token</DialogTitle>
                            <DialogDescription>
                                Save it now, in your password manager for example. It is not shown again.
                            </DialogDescription>
                        </DialogHeader>
                        <CopyField id="new-operator-token" label="Operator token" value={token}/>
                        <DialogFooter>
                            <Button onClick={() => show(false)}>I saved it</Button>
                        </DialogFooter>
                    </>
                ) : (
                    <form onSubmit={submit} className="space-y-4">
                        <DialogHeader>
                            <DialogTitle>Rotate the operator token?</DialogTitle>
                            <DialogDescription>
                                The current token stops working at once and other open dashboards are signed out. This
                                one stays signed in.
                            </DialogDescription>
                        </DialogHeader>
                        {/* Tells password managers whose token this is, as saved by the operator login. */}
                        <input type="text" name="username" autoComplete="username" value={resolver} readOnly tabIndex={-1}
                               aria-hidden className="sr-only"/>
                        <div className="space-y-1.5">
                            <Label htmlFor="current-operator-token">Current operator token</Label>
                            <Input id="current-operator-token" name="password" type="password" autoComplete="current-password"
                                   autoFocus value={current} onChange={(e) => setCurrent(e.target.value)} className="font-mono"/>
                            {rotate.error && (
                                <p className="text-xs text-destructive">
                                    {errorStatus(rotate.error) === 403 ? 'Wrong operator token.' : operatorTokenError(rotate.error)}
                                </p>
                            )}
                        </div>
                        <DialogFooter>
                            <Button type="button" variant="ghost" disabled={rotate.isPending} onClick={() => show(false)}>Cancel</Button>
                            <Button type="submit" variant="destructive" disabled={rotate.isPending || !current.trim()}>
                                {rotate.isPending && <Loader2 className="mr-2 h-4 w-4 animate-spin"/>}
                                Rotate
                            </Button>
                        </DialogFooter>
                    </form>
                )}
            </DialogContent>
        </Dialog>
    )
}
