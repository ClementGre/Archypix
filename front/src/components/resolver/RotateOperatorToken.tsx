import {KeyRound} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {ConfirmDialog} from '@/components/common/ConfirmDialog'
import {CopyField} from '@/components/common/CopyField'
import {useRotateOperatorToken} from '@/hooks/useResolverAdmin'
import {apiErrorMessage, errorStatus} from '@/api/client'

/** Replaces the operator token and shows the new one once (feature 43 §3.2). */
export function RotateOperatorToken() {
    const rotate = useRotateOperatorToken()
    const run = () => rotate.mutate(undefined, {
        onError: (e) => toast.error('Could not rotate the operator token', {
            description: errorStatus(e) === 409
                ? 'It is set by RESOLVER_ADMIN_TOKEN: change it there and restart the resolver.'
                : apiErrorMessage(e),
        }),
    })
    return (
        <>
            <ConfirmDialog
                trigger={
                    <Button variant="outline" size="sm" className="h-8 gap-1.5" disabled={rotate.isPending}>
                        <KeyRound className="h-3.5 w-3.5"/> Rotate operator token
                    </Button>
                }
                title="Rotate the operator token?"
                description="The current token stops working at once. Other open dashboards sign out within 15 minutes; this one stays signed in."
                confirmLabel="Rotate"
                destructive
                onConfirm={run}
            />
            {rotate.data && (
                <Dialog open onOpenChange={(open) => !open && rotate.reset()}>
                    {/* The token cannot be shown again: a stray click or key must not close it. */}
                    <DialogContent onInteractOutside={(e) => e.preventDefault()} onEscapeKeyDown={(e) => e.preventDefault()}>
                        <DialogHeader>
                            <DialogTitle>New operator token</DialogTitle>
                            <DialogDescription>
                                Save it now, in your password manager for example. It is not shown again.
                            </DialogDescription>
                        </DialogHeader>
                        <CopyField id="operator-token" label="Operator token" value={rotate.data.token}/>
                        <DialogFooter>
                            <Button onClick={() => rotate.reset()}>I saved it</Button>
                        </DialogFooter>
                    </DialogContent>
                </Dialog>
            )}
        </>
    )
}
