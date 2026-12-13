import {Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {useInstanceInfo} from '@/hooks/useInstanceInfo'
import {APP_VERSION, originFor} from '@/lib/constants'
import {useAuthStore} from '@/stores/auth'

/** The versions of this app, of the user's backend and of their resolver (feature 42 §7). */
export function AboutDialog({open, onOpenChange}: { open: boolean; onOpenChange: (open: boolean) => void }) {
    const backendUrl = useAuthStore((s) => s.backendUrl)
    const instance = useAuthStore((s) => s.instance)
    const isResolver = useAuthStore((s) => s.isResolver)
    const backend = useInstanceInfo(open ? backendUrl : null)
    const resolver = useInstanceInfo(open && isResolver && instance ? originFor(instance) : null)

    const rows: [string, string | undefined, string | null][] = [
        ['App', APP_VERSION, null],
        ['Backend', backend.data?.version, backendUrl],
        ...(isResolver ? [['Resolver', resolver.data?.version, instance] as [string, string | undefined, string | null]] : []),
    ]
    return (
        <Dialog open={open} onOpenChange={onOpenChange}>
            <DialogContent className="max-w-sm">
                <DialogHeader>
                    <DialogTitle>About Archypix</DialogTitle>
                    <DialogDescription>Self-hosted, federated photo organization.</DialogDescription>
                </DialogHeader>
                <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 text-sm">
                    {rows.map(([label, version, where]) => (
                        <div key={label} className="contents">
                            <dt className="text-muted-foreground">{label}</dt>
                            <dd className="min-w-0">
                                <span className="font-mono">{version ?? '—'}</span>
                                {where && <span className="block truncate text-xs text-muted-foreground">{where}</span>}
                            </dd>
                        </div>
                    ))}
                </dl>
            </DialogContent>
        </Dialog>
    )
}
