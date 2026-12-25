import {type ReactNode, useState} from 'react'
import {Loader2, RefreshCw} from 'lucide-react'
import {toast} from 'sonner'
import {Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger,} from '@/components/ui/dialog'
import {Button} from '@/components/ui/button'
import {Label} from '@/components/ui/label'
import {Switch} from '@/components/ui/switch'
import {CopyField} from '@/components/common/CopyField'
import {useWebdav, useWebdavMutations} from '@/hooks/useHierarchies'
import {apiErrorMessage} from '@/api/client'
import {useAuthStore} from '@/stores/auth'

/** Mount-info popup: the WebDAV URL + token (hidden by default), a regenerate button and a use_redirect toggle. */
export function WebdavDialog({hierarchyId, trigger}: { hierarchyId: string; trigger: ReactNode }) {
    const [open, setOpen] = useState(false)
    return (
        <Dialog open={open} onOpenChange={setOpen}>
            <DialogTrigger asChild>{trigger}</DialogTrigger>
            <DialogContent>
                <DialogHeader>
                    <DialogTitle>WebDAV mount</DialogTitle>
                    <DialogDescription>
                        Connect this hierarchy as a network drive in your file manager. Use the URL, username
                        and password below to set up the connection.
                    </DialogDescription>
                </DialogHeader>
                {/* Mounts the body only when open, so the token isn't minted until the dialog is shown. */}
                {open && <WebdavBody hierarchyId={hierarchyId}/>}
            </DialogContent>
        </Dialog>
    )
}

function WebdavBody({hierarchyId}: { hierarchyId: string }) {
    const {data, isPending, isError, error} = useWebdav(hierarchyId)
    const {regenerate, setUseRedirect} = useWebdavMutations(hierarchyId)
    const username = useAuthStore((s) => s.user?.username)
    const [showToken, setShowToken] = useState(false)

    if (isPending) {
        return (
            <div className="flex items-center justify-center py-8 text-muted-foreground">
                <Loader2 className="h-4 w-4 animate-spin"/>
            </div>
        )
    }
    if (isError || !data) {
        return <p className="py-4 text-sm text-muted-foreground">{apiErrorMessage(error)}</p>
    }

    return (
        <div className="space-y-4">
            {!data.enabled && (
                <p className="rounded-md bg-muted px-3 py-2 text-xs text-muted-foreground">
                    This hierarchy is disabled. The mount will not respond until you enable it.
                </p>
            )}

            <CopyField id="webdav-url" label="Mount URL" value={data.url}/>
            <CopyField id="webdav-username" label="Username" value={username ? `@${username}` : ''}/>

            {/* Token */}
            <div className="space-y-1.5">
                <CopyField id="webdav-token" label="Password (token)" value={data.token} shown={showToken} onShownChange={setShowToken}/>
                <Button
                    variant="ghost"
                    size="sm"
                    className="h-7 gap-1.5 text-xs text-muted-foreground"
                    disabled={regenerate.isPending}
                    onClick={() =>
                        regenerate.mutate(undefined, {
                            onSuccess: () => {
                                setShowToken(true)
                                toast.success('Token regenerated. Re-mount any connected clients.')
                            },
                            onError: (e) => toast.error(apiErrorMessage(e)),
                        })
                    }
                >
                    {regenerate.isPending ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin"/>
                    ) : (
                        <RefreshCw className="h-3.5 w-3.5"/>
                    )}
                    Regenerate token
                </Button>
            </div>

            {/* use_redirect toggle */}
            <div className="flex items-start justify-between gap-4 rounded-md border border-border px-3 py-2.5">
                <div className="space-y-0.5">
                    <Label htmlFor="webdav-redirect" className="text-sm">
                        Redirect reads
                    </Label>
                    <p className="text-xs text-muted-foreground">
                        When on, file reads 302-redirect to presigned URLs. When off, the backend proxies the bytes.
                    </p>
                </div>
                <Switch
                    id="webdav-redirect"
                    checked={data.use_redirect}
                    disabled={setUseRedirect.isPending}
                    onCheckedChange={(v) =>
                        setUseRedirect.mutate(v, {
                            onError: (e) => toast.error(apiErrorMessage(e)),
                        })
                    }
                />
            </div>
        </div>
    )
}
