import {useState} from 'react'
import {ScanFace, Sparkles} from 'lucide-react'
import {toast} from 'sonner'
import {notify} from '@/stores/history'
import {useQueryClient} from '@tanstack/react-query'
import {Button} from '@/components/ui/button'
import {Label} from '@/components/ui/label'
import {Skeleton} from '@/components/ui/skeleton'
import {Switch} from '@/components/ui/switch'
import {
    AlertDialog,
    AlertDialogCancel,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogFooter,
    AlertDialogHeader,
    AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import {StarterPieceList} from '@/components/onboarding/StarterPieces'
import {PIECES} from '@/components/onboarding/pieces'
import {apiErrorMessage} from '@/api/client'
import {useSettings, useUpdateSettings} from '@/hooks/useSettings'
import {useEditStarter, useStarter} from '@/hooks/useStarter'
import {invalidatePicturesAndTags} from '@/lib/invalidation'
import type {StarterPiece} from '@/lib/types'
import {SettingsSection} from './form'

export function OrganisationTab() {
    return (
        <>
            <FacesSection/>
            <StarterSection/>
        </>
    )
}

// Feature 40 §17 — applied at once: turning it off deletes data.
function FacesSection() {
    const qc = useQueryClient()
    const {data: settings} = useSettings()
    const update = useUpdateSettings()
    const [confirm, setConfirm] = useState(false)
    const set = (faces_enabled: boolean) =>
        update.mutate({faces_enabled}, {
            onSuccess: () => {
                setConfirm(false)
                // The people model and every board, face and tag derived from it go or come.
                if (!faces_enabled) qc.removeQueries({queryKey: ['grouping']})
                void qc.invalidateQueries({queryKey: ['tagging']})
                invalidatePicturesAndTags(qc)
                notify(faces_enabled ? 'Face recognition is on' : 'Face recognition is off')
            },
            onError: (e) => toast.error('Could not change face recognition', {description: apiErrorMessage(e)}),
        })
    return (
        <SettingsSection icon={ScanFace} title="Faces">
            <div className="flex items-start justify-between gap-4">
                <div className="space-y-1">
                    <Label htmlFor="faces-enabled">Recognise people</Label>
                    <p className="text-xs text-muted-foreground">
                        Groups the faces in your pictures into people you can name and tag. Face data stays on
                        your instance, and travels only with pictures you share.
                    </p>
                </div>
                <Switch id="faces-enabled" checked={settings?.faces_enabled ?? false} disabled={!settings || update.isPending}
                        onCheckedChange={(on) => (on ? set(true) : setConfirm(true))}/>
            </div>
            <AlertDialog open={confirm} onOpenChange={setConfirm}>
                <AlertDialogContent>
                    <AlertDialogHeader>
                        <AlertDialogTitle>Turn face recognition off?</AlertDialogTitle>
                        <AlertDialogDescription>
                            Your people, their learned faces, pins and corrections, and your “not a person” marks are
                            deleted, along with the people views and the tags they produced. Tags you added yourself
                            stay as ordinary tags. There is no undo.
                        </AlertDialogDescription>
                    </AlertDialogHeader>
                    <AlertDialogFooter>
                        <AlertDialogCancel>Cancel</AlertDialogCancel>
                        <Button variant="destructive" disabled={update.isPending} onClick={() => set(false)}>Turn off</Button>
                    </AlertDialogFooter>
                </AlertDialogContent>
            </AlertDialog>
        </SettingsSection>
    )
}

/** Add a starter piece the account lacks (feature 41 §2); removing one goes through its own page. */
function StarterSection() {
    const {data: states} = useStarter()
    const edit = useEditStarter()
    const add = (id: StarterPiece) =>
        edit.mutate({add: [id]}, {
            onSuccess: () => notify(`${PIECES[id].label} added`),
            onError: (e) => toast.error(apiErrorMessage(e)),
        })
    return (
        <SettingsSection icon={Sparkles} title="Starter setup">
            {states ? (
                <StarterPieceList states={states} control={(s) => s.present
                    ? <span className="text-xs text-muted-foreground">Set up</span>
                    : <Button size="sm" variant="outline" disabled={!s.available || edit.isPending}
                              title={s.available ? undefined : 'Its tags are already in use, or faces are off'}
                              onClick={() => add(s.id)}>Add</Button>}/>
            ) : <Skeleton className="h-24 w-full"/>}
        </SettingsSection>
    )
}
