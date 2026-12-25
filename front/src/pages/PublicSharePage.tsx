import {useEffect, useMemo} from 'react'
import {useParams} from 'react-router-dom'
import {useQuery} from '@tanstack/react-query'
import {Loader2, Lock} from 'lucide-react'
import type {PublicShareMeta} from '@/api/publicShares'
import {getPublicMeta, resolvePublicBackend} from '@/api/publicShares'
import {apiErrorMessage} from '@/api/client'
import {Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {PublicTopBar} from '@/components/public/PublicTopBar'
import {PublicGallery} from '@/components/public/PublicGallery'
import {PublicDetailPanel} from '@/components/public/PublicDetailPanel'
import {PublicStatusBar} from '@/components/public/PublicStatusBar'
import type {PublicShareContext} from '@/components/public/context'
import {PublicShareProvider} from '@/components/public/context'
import {PictureSourceProvider} from '@/components/photos/pictureSource'
import {usePublicPictureSource} from '@/components/public/publicPictureSource'
import {UnlockForm} from '@/components/public/UnlockForm'
import {useUnlockSession} from '@/components/public/useUnlockSession'
import {SidePanel} from '@/components/layout/SidePanel'
import {useUIStore} from '@/stores/ui'
import {useSelectionStore} from '@/stores/selection'
import {useIsMobile} from '@/hooks/useMediaQuery'

/** Keep every public share page out of search indexes (§13). */
function useNoIndex() {
    useEffect(() => {
        const tag = document.createElement('meta')
        tag.name = 'robots'
        tag.content = 'noindex, nofollow'
        document.head.appendChild(tag)
        return () => {
            document.head.removeChild(tag)
        }
    }, [])
}

export default function PublicSharePage() {
    useNoIndex()
    const {globalDomain = '', username = '', token = ''} = useParams()

    const backendQ = useQuery({
        queryKey: ['publicBackend', globalDomain, username],
        queryFn: () => resolvePublicBackend(username, globalDomain),
        retry: false,
    })
    const backendUrl = backendQ.data
    const {session, prompting, unlock, cancel, withSession} = useUnlockSession(backendUrl, token)
    const metaQ = useQuery({
        queryKey: ['publicMeta', backendUrl, token],
        queryFn: () => getPublicMeta(backendUrl!, token),
        enabled: !!backendUrl,
        retry: false,
    })

    if (backendQ.isPending || (backendUrl && metaQ.isPending)) {
        return <Centered><Loader2 className="h-6 w-6 animate-spin text-muted-foreground"/></Centered>
    }
    if (backendQ.isError) {
        return <ErrorCard title="Share unavailable" message={apiErrorMessage(backendQ.error)}/>
    }
    if (metaQ.isError || !metaQ.data || !backendUrl) {
        return (
            <ErrorCard
                title="This link is invalid or has been revoked"
                message="Ask the owner for a fresh link."
            />
        )
    }
    const meta = metaQ.data

    if (meta.requires_password && !session) {
        return <PasswordGate meta={meta} onUnlock={unlock}/>
    }

    return (
        <>
            <UnlockedShare
                backendUrl={backendUrl}
                token={token}
                ownerUsername={username}
                globalDomain={globalDomain}
                meta={meta}
                withSession={withSession}
            />
            {prompting && <UnlockPrompt onUnlock={unlock} onCancel={cancel}/>}
        </>
    )
}

function UnlockedShare({backendUrl, token, ownerUsername, globalDomain, meta, withSession}: PublicShareContext) {
    const rightSidebarOpen = useUIStore((s) => s.rightSidebarOpen)
    const rightSidebarWidth = useUIStore((s) => s.rightSidebarWidth)
    const setRightWidth = useUIStore((s) => s.setRightWidth)
    const mobileDrawer = useUIStore((s) => s.mobileDrawer)
    const closeMobileDrawer = useUIStore((s) => s.closeMobileDrawer)
    const isMobile = useIsMobile()
    const rightOpen = isMobile ? mobileDrawer === 'right' : rightSidebarOpen

    // The public page shares the global feature-14 selection store with the app; clear it on
    // enter/leave so a selection never bleeds between the app and a public album (different id spaces).
    const clearSelection = useSelectionStore((s) => s.clear)
    useEffect(() => {
        clearSelection()
        return clearSelection
    }, [clearSelection])

    const ctx: PublicShareContext = useMemo(
        () => ({backendUrl, token, ownerUsername, globalDomain, meta, withSession}),
        [backendUrl, token, ownerUsername, globalDomain, meta, withSession],
    )

    const pictureSource = usePublicPictureSource({
        backendUrl,
        token,
        withSession,
        canDownload: meta.permissions.allow_originals,
    })

    return (
        <PublicShareProvider value={ctx}>
            <PictureSourceProvider value={pictureSource}>
                <div className="flex min-h-dvh flex-col bg-background text-foreground md:h-dvh">
                    <PublicTopBar/>
                    <div className="flex min-h-0 flex-1">
                        <main className="min-w-0 flex-1 md:overflow-y-auto">
                            <PublicGallery/>
                        </main>
                        {/* Resizable, mobile-drawer details panel — the shared workspace SidePanel. */}
                        <SidePanel
                            side="right"
                            width={rightSidebarWidth}
                            onResize={setRightWidth}
                            open={rightOpen}
                            onClose={closeMobileDrawer}
                        >
                            <div className="h-full overflow-y-auto">
                                <PublicDetailPanel/>
                            </div>
                        </SidePanel>
                    </div>
                    <PublicStatusBar/>
                </div>
            </PictureSourceProvider>
        </PublicShareProvider>
    )
}

function PasswordGate({meta, onUnlock}: { meta: PublicShareMeta; onUnlock: (password: string) => Promise<void> }) {
    return (
        <Centered>
            <div className="w-full max-w-sm rounded-lg border border-border bg-card p-6 shadow-sm">
                <div className="mb-4 flex items-center gap-2">
                    <Lock className="h-5 w-5 text-muted-foreground"/>
                    <h1 className="text-lg font-semibold">{meta.name}</h1>
                </div>
                <p className="mb-4 text-sm text-muted-foreground">This share is password-protected.</p>
                <UnlockForm onUnlock={onUnlock}/>
            </div>
        </Centered>
    )
}

/** Asks again over whatever is on screen, so an upload in progress keeps its files. */
function UnlockPrompt({onUnlock, onCancel}: { onUnlock: (password: string) => Promise<void>; onCancel: () => void }) {
    return (
        <Dialog open onOpenChange={(open) => !open && onCancel()}>
            <DialogContent className="max-w-sm">
                <DialogHeader>
                    <DialogTitle>Enter the password again</DialogTitle>
                    <DialogDescription>
                        Access to this share has expired. What you were doing resumes once it is unlocked.
                    </DialogDescription>
                </DialogHeader>
                <UnlockForm onUnlock={onUnlock}/>
            </DialogContent>
        </Dialog>
    )
}

function Centered({children}: { children: React.ReactNode }) {
    return <div className="flex h-dvh items-center justify-center bg-background p-4 text-foreground">{children}</div>
}

function ErrorCard({title, message}: { title: string; message: string }) {
    return (
        <Centered>
            <div className="w-full max-w-md rounded-lg border border-border bg-card p-6 text-center shadow-sm">
                <h1 className="text-lg font-semibold">{title}</h1>
                <p className="mt-2 text-sm text-muted-foreground">{message}</p>
            </div>
        </Centered>
    )
}
