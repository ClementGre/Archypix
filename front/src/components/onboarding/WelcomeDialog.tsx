// First-run Welcome dialog (feature 41 §3.1): what was set up, the two settings a default cannot
// guess, the ways to get photos in. Closing applies the choices, refetches, then starts the tour.
import {useState} from 'react'
import {useQueryClient} from '@tanstack/react-query'
import {Loader2} from 'lucide-react'
import {toast} from 'sonner'
import {Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {Button} from '@/components/ui/button'
import {Label} from '@/components/ui/label'
import {RadioGroup, RadioGroupItem} from '@/components/ui/radio-group'
import {Switch} from '@/components/ui/switch'
import {editStarter} from '@/api/settings'
import {apiErrorMessage} from '@/api/client'
import {useSettings, useUpdateSettings} from '@/hooks/useSettings'
import {refreshAfterStarter, useStarter} from '@/hooks/useStarter'
import {useTourStore} from '@/stores/tour'
import {useAuthStore} from '@/stores/auth'
import type {Hemisphere, StarterPiece} from '@/lib/types'
import {StarterPieceList} from './StarterPieces'
import {GetPhotosIn} from './GetPhotosIn'

export function WelcomeDialog() {
    const {data: settings} = useSettings()
    const fresh = !!settings && settings.onboarded_at === null
    // Mounted only while open, so its draft starts from the seeded state.
    return fresh ? <Welcome faces={settings.faces_enabled} hemisphere={settings.hemisphere}/> : null
}

function Welcome({faces: initialFaces, hemisphere: initialHemisphere}: { faces: boolean; hemisphere: Hemisphere }) {
    const qc = useQueryClient()
    const name = useAuthStore((s) => s.user?.display_name)
    const {data: states} = useStarter()
    const updateSettings = useUpdateSettings()
    const startTour = useTourStore((s) => s.start)
    const [off, setOff] = useState<Set<StarterPiece>>(new Set())
    const [faces, setFaces] = useState(initialFaces)
    const [hemisphere, setHemisphere] = useState(initialHemisphere)
    const [progress, setProgress] = useState<number | null>(null)

    const present = (states ?? []).filter((s) => s.present)
    const toggle = (id: StarterPiece, on: boolean) =>
        setOff((prev) => {
            const next = new Set(prev)
            if (on) next.delete(id)
            else next.add(id)
            return next
        })

    const finish = async (choices: boolean, tour: boolean) => {
        setProgress(0)
        try {
            if (choices) {
                // Faces off deletes the people model server-side; the piece needs no removal then.
                const remove = [...off].filter((p) => faces || p !== 'people')
                if (remove.length) await editStarter({remove})
                await updateSettings.mutateAsync({faces_enabled: faces, hemisphere})
                await refreshAfterStarter(qc, (done, total) => setProgress(done / total))
            }
            // Last: it closes this dialog, so the progress bar stays up until everything is loaded.
            await updateSettings.mutateAsync({onboarded: true})
            if (tour) startTour()
        } catch (e) {
            setProgress(null)
            toast.error(apiErrorMessage(e))
        }
    }
    const busy = progress !== null

    return (
        <Dialog open onOpenChange={(o) => !o && !busy && void finish(false, false)}>
            {/* An outside click may land in the upload dialog opened from here: it must not skip. */}
            <DialogContent className="max-h-[90dvh] overflow-y-auto sm:max-w-lg" onInteractOutside={(e) => e.preventDefault()}>
                <DialogHeader>
                    <DialogTitle>Welcome{name ? `, ${name}` : ''}</DialogTitle>
                    <DialogDescription>
                        Your library organises itself. This is what is set up; switch off what you do not want.
                    </DialogDescription>
                </DialogHeader>

                {states ? (
                    <StarterPieceList states={present} control={(s) => {
                        const facesOff = s.id === 'people' && !faces
                        return <Switch checked={!off.has(s.id) && !facesOff} disabled={busy || facesOff}
                                       onCheckedChange={(on) => toggle(s.id, on)} aria-label={s.id}/>
                    }}/>
                ) : <Loader2 className="mx-auto h-4 w-4 animate-spin text-muted-foreground"/>}

                <div className="space-y-3 rounded-lg border p-3 text-sm">
                    <label className="flex items-center justify-between gap-3">
                        <span>
                            Recognise faces
                            <span className="block text-xs text-muted-foreground">Group photos by person. Faces stay on your instance.</span>
                        </span>
                        <Switch checked={faces} onCheckedChange={setFaces} disabled={busy}/>
                    </label>
                    <div className="flex items-center justify-between gap-3">
                        <span>
                            Hemisphere
                            <span className="block text-xs text-muted-foreground">For grouping by season.</span>
                        </span>
                        <RadioGroup value={hemisphere} onValueChange={(v) => setHemisphere(v as Hemisphere)}
                                    className="flex gap-3" disabled={busy}>
                            {(['north', 'south'] as const).map((h) => (
                                <Label key={h} className="flex items-center gap-1.5 font-normal capitalize">
                                    <RadioGroupItem value={h}/> {h}
                                </Label>
                            ))}
                        </RadioGroup>
                    </div>
                </div>

                <div className="space-y-2">
                    <p className="text-sm font-medium">Get your photos in</p>
                    <GetPhotosIn/>
                </div>

                {busy && (
                    <div className="space-y-1" role="progressbar" aria-valuenow={Math.round(progress * 100)}>
                        <p className="text-xs text-muted-foreground">Setting up your library…</p>
                        <div className="h-1.5 overflow-hidden rounded-full bg-muted">
                            <div className="h-full bg-primary transition-all" style={{width: `${Math.max(5, progress * 100)}%`}}/>
                        </div>
                    </div>
                )}

                <DialogFooter className="gap-2 sm:gap-2">
                    <Button variant="ghost" disabled={busy} onClick={() => void finish(false, false)}>Skip</Button>
                    <Button variant="outline" disabled={busy} onClick={() => void finish(true, false)}>Done</Button>
                    <Button disabled={busy} onClick={() => void finish(true, true)}>Show me around</Button>
                </DialogFooter>
            </DialogContent>
        </Dialog>
    )
}
