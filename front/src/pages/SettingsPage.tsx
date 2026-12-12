import {useEffect, useState} from 'react'
import {useNavigate} from 'react-router-dom'
import {Eye, HardDrive, Loader2, ScanFace, SlidersHorizontal, Sparkles, Ticket, Trash2, UserCog, Users} from 'lucide-react'
import {toast} from 'sonner'
import {useQueryClient} from '@tanstack/react-query'
import {Card, CardContent, CardHeader, CardTitle} from '@/components/ui/card'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {Button} from '@/components/ui/button'
import {RadioGroup, RadioGroupItem} from '@/components/ui/radio-group'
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
import {NumberInput} from '@/components/ui/number-input'
import {STORAGE_SEGMENT_CLASS, StorageBar} from '@/components/StorageBar'
import {InvitesManager} from '@/components/admin/InvitesManager'
import {ShowAllMenu} from '@/components/photos/SensitiveVeil'
import {useAuthStore} from '@/stores/auth'
import {apiErrorMessage} from '@/api/client'
import {useAdvancedUi, useSettings, useStorage, useUpdateProfile, useUpdateSettings} from '@/hooks/useSettings'
import {useEditStarter, useStarter} from '@/hooks/useStarter'
import {StarterPieceList} from '@/components/onboarding/StarterPieces'
import {PIECES} from '@/components/onboarding/pieces'
import {useInvitations, useInviteMutations, useInvites, useRegistrationInfo} from '@/hooks/useInvites'
import {cn, formatBytes} from '@/lib/utils'
import {invalidatePicturesAndTags} from '@/lib/invalidation'
import type {Hemisphere, SensitiveDisplayMode, StarterPiece, VersioningMode} from '@/lib/types'

// ---------- Account (profile + library) — one form, explicit Save ----------

const VERSIONING_OPTIONS: { value: VersioningMode; label: string; description: string }[] = [
    {value: 'none', label: 'No versioning', description: 'Never keep previous versions.'},
    {value: 'original_copy', label: 'Original copy', description: 'Snapshot the original once, on first edit.'},
    {value: 'full_versioning', label: 'Full versioning', description: 'Snapshot before every visual edit.'},
]

// Feature 38 §3. A curtain against accidental viewing, not access control — the copy says so.
const SENSITIVE_OPTIONS: { value: SensitiveDisplayMode; label: string; description: string }[] = [
    {value: 'visible', label: 'Visible', description: 'Show them like any other picture, with a red marker.'},
    {value: 'blurred', label: 'Blurred', description: 'A blurred placeholder until you reveal them.'},
    {value: 'redacted', label: 'Redacted', description: 'A dark tile — not even the colours show.'},
    {value: 'hidden', label: 'Hidden', description: 'Left out of the gallery; shown redacted inside a sensitive tag.'},
]

function AccountCard() {
    const user = useAuthStore((s) => s.user)
    const instance = useAuthStore((s) => s.instance)
    const {data: settings, isLoading} = useSettings()
    const updateProfile = useUpdateProfile()
    const updateSettings = useUpdateSettings()

    // Local draft, seeded from server state; committed only on Save (no autosave).
    const [displayName, setDisplayName] = useState('')
    const [email, setEmail] = useState('')
    const [versioning, setVersioning] = useState<VersioningMode>('none')
    const [retention, setRetention] = useState(30)
    const [hemisphere, setHemisphere] = useState<Hemisphere>('north')
    const [sensitiveMode, setSensitiveMode] = useState<SensitiveDisplayMode>('blurred')

    useEffect(() => {
        if (user) {
            setDisplayName(user.display_name)
            setEmail(user.email)
        }
    }, [user])
    useEffect(() => {
        if (settings) {
            setVersioning(settings.versioning_mode)
            setRetention(settings.trash_retention_days)
            setHemisphere(settings.hemisphere)
            setSensitiveMode(settings.sensitive_display_mode)
        }
    }, [settings])

    const profileDirty = !!user && (displayName !== user.display_name || email !== user.email)
    const settingsDirty =
        !!settings &&
        (versioning !== settings.versioning_mode ||
            retention !== settings.trash_retention_days ||
            hemisphere !== settings.hemisphere ||
            sensitiveMode !== settings.sensitive_display_mode)
    const dirty = profileDirty || settingsDirty
    const busy = updateProfile.isPending || updateSettings.isPending

    const save = async () => {
        if (!displayName.trim()) return toast.error('Display name is required')
        if (!/.+@.+\..+/.test(email)) return toast.error('A valid email is required')
        if (retention < 1 || retention > 3650) return toast.error('Retention must be between 1 and 3650 days')
        try {
            if (profileDirty) await updateProfile.mutateAsync({display_name: displayName.trim(), email: email.trim()})
            if (settingsDirty) {
                await updateSettings.mutateAsync({
                    versioning_mode: versioning,
                    trash_retention_days: retention,
                    hemisphere,
                    sensitive_display_mode: sensitiveMode,
                })
            }
            toast.success('Changes saved')
        } catch (e) {
            toast.error('Could not save changes', {description: apiErrorMessage(e)})
        }
    }

    const reset = () => {
        if (user) {
            setDisplayName(user.display_name)
            setEmail(user.email)
        }
        if (settings) {
            setVersioning(settings.versioning_mode)
            setRetention(settings.trash_retention_days)
            setHemisphere(settings.hemisphere)
            setSensitiveMode(settings.sensitive_display_mode)
        }
    }

    return (
        <Card>
            <CardHeader>
                <CardTitle className="flex items-center gap-2">
                    <UserCog className="h-4 w-4"/>
                    Account
                </CardTitle>
            </CardHeader>
            <CardContent className="space-y-6">
                <div className="text-sm text-muted-foreground">
                    <span className="font-mono">@{user?.username ?? '…'}:{instance ?? '…'}</span>
                </div>

                <div className="grid gap-4 sm:grid-cols-2">
                    <div className="space-y-1.5">
                        <Label htmlFor="display_name">Display name</Label>
                        <Input id="display_name" value={displayName} onChange={(e) => setDisplayName(e.target.value)}/>
                    </div>
                    <div className="space-y-1.5">
                        <Label htmlFor="email">Email</Label>
                        <Input id="email" type="email" value={email} onChange={(e) => setEmail(e.target.value)}/>
                    </div>
                </div>

                <div className="space-y-3">
                    <Label>Versioning mode</Label>
                    {isLoading ? (
                        <div className="space-y-2">{Array.from({length: 3}).map((_, i) => <Skeleton key={i} className="h-5 w-56"/>)}</div>
                    ) : (
                        <RadioGroup value={versioning} onValueChange={(v) => setVersioning(v as VersioningMode)}>
                            {VERSIONING_OPTIONS.map((opt) => (
                                <div key={opt.value} className="flex items-start gap-3">
                                    <RadioGroupItem value={opt.value} id={`versioning-${opt.value}`} className="mt-0.5"/>
                                    <div>
                                        <Label htmlFor={`versioning-${opt.value}`} className="font-medium">{opt.label}</Label>
                                        <p className="text-xs text-muted-foreground">{opt.description}</p>
                                    </div>
                                </div>
                            ))}
                        </RadioGroup>
                    )}
                </div>

                <div className="space-y-1.5">
                    <Label htmlFor="trash-retention">Trash retention</Label>
                    <div className="flex items-center gap-2">
                        <NumberInput
                            id="trash-retention"
                            className="h-10 w-28"
                            min={1}
                            max={3650}
                            step={1}
                            value={retention}
                            onChange={(e) => setRetention(Math.round(Number(e.target.value) || 0))}
                        />
                        <span className="text-sm text-muted-foreground">days</span>
                    </div>
                    <p className="text-xs text-muted-foreground">
                        How long your trashed photos are kept before being permanently deleted (1–3650).
                    </p>
                </div>

                {/* Season grouping is the viewer's convention, applied to every photo regardless of
                    where it was taken (feature 34 §3). */}
                <div className="space-y-1.5">
                    <Label htmlFor="hemisphere">Seasons</Label>
                    <RadioGroup value={hemisphere} onValueChange={(v) => setHemisphere(v as Hemisphere)}
                                className="flex gap-6">
                        {(['north', 'south'] as const).map((h) => (
                            <div key={h} className="flex items-center gap-2">
                                <RadioGroupItem value={h} id={`hemisphere-${h}`}/>
                                <Label htmlFor={`hemisphere-${h}`} className="font-normal">
                                    {h === 'north' ? 'Northern hemisphere' : 'Southern hemisphere'}
                                </Label>
                            </div>
                        ))}
                    </RadioGroup>
                    <p className="text-xs text-muted-foreground">
                        Which months count as which season when photos are grouped by season.
                    </p>
                </div>

                <div className="space-y-3">
                    <Label>Sensitive pictures</Label>
                    <p className="text-xs text-muted-foreground">
                        Pictures under a tag marked <em>Sensitive</em>. This only changes how this app shows
                        them: they are still shared, synced over WebDAV, and downloadable.
                    </p>
                    <RadioGroup value={sensitiveMode} onValueChange={(v) => setSensitiveMode(v as SensitiveDisplayMode)}>
                        {SENSITIVE_OPTIONS.map((opt) => (
                            <div key={opt.value} className="flex items-start gap-3">
                                <RadioGroupItem value={opt.value} id={`sensitive-${opt.value}`} className="mt-0.5"/>
                                <div>
                                    <Label htmlFor={`sensitive-${opt.value}`} className="font-medium">{opt.label}</Label>
                                    <p className="text-xs text-muted-foreground">{opt.description}</p>
                                </div>
                            </div>
                        ))}
                    </RadioGroup>
                    {/* Tab-only and never saved (§4) — the countdown lives in the top bar. */}
                    {settings?.sensitive_display_mode !== 'visible' && (
                        <ShowAllMenu>
                            <Button variant="outline" size="sm">
                                <Eye className="mr-1.5 h-4 w-4"/> Show them in this tab for a while…
                            </Button>
                        </ShowAllMenu>
                    )}
                </div>

                <div className="flex items-center gap-2">
                    <Button onClick={save} disabled={!dirty || busy}>
                        {busy && <Loader2 className="mr-2 h-4 w-4 animate-spin"/>}
                        Save changes
                    </Button>
                    {dirty && (
                        <Button variant="ghost" onClick={reset} disabled={busy}>Discard</Button>
                    )}
                </div>
            </CardContent>
        </Card>
    )
}

// ---------- Faces (feature 40 §17) — applied at once: turning it off deletes data ----------

/** Add a starter piece the account lacks (feature 41 §2); removing one goes through its own page. */
function StarterCard() {
    const {data: states} = useStarter()
    const edit = useEditStarter()
    const add = (id: StarterPiece) =>
        edit.mutate({add: [id]}, {
            onSuccess: () => toast.success(`${PIECES[id].label} added`),
            onError: (e) => toast.error(apiErrorMessage(e)),
        })
    return (
        <Card>
            <CardHeader>
                <CardTitle className="flex items-center gap-2"><Sparkles className="h-4 w-4"/>Starter setup</CardTitle>
            </CardHeader>
            <CardContent>
                {states ? (
                    <StarterPieceList states={states} control={(s) => s.present
                        ? <span className="text-xs text-muted-foreground">Set up</span>
                        : <Button size="sm" variant="outline" disabled={!s.available || edit.isPending}
                                  title={s.available ? undefined : 'Its tags are already in use, or faces are off'}
                                  onClick={() => add(s.id)}>Add</Button>}/>
                ) : <Skeleton className="h-24 w-full"/>}
            </CardContent>
        </Card>
    )
}

function AdvancedCard() {
    const [advanced, setAdvanced] = useAdvancedUi()
    return (
        <Card>
            <CardHeader>
                <CardTitle className="flex items-center gap-2"><SlidersHorizontal className="h-4 w-4"/>Advanced mode</CardTitle>
            </CardHeader>
            <CardContent>
                <div className="flex items-start justify-between gap-4">
                    <p className="text-xs text-muted-foreground">
                        Shows the engine-level settings everywhere: what automations and smart groups apply to,
                        manual-tag pruning, model tuning. Off, they stay one click away under “Advanced”.
                    </p>
                    <Switch checked={advanced} onCheckedChange={setAdvanced} aria-label="Advanced mode"/>
                </div>
            </CardContent>
        </Card>
    )
}

function FacesCard() {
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
                toast.success(faces_enabled ? 'Face recognition is on' : 'Face recognition is off')
            },
            onError: (e) => toast.error('Could not change face recognition', {description: apiErrorMessage(e)}),
        })
    return (
        <Card>
            <CardHeader>
                <CardTitle className="flex items-center gap-2"><ScanFace className="h-4 w-4"/>Faces</CardTitle>
            </CardHeader>
            <CardContent className="space-y-2">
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
            </CardContent>
            <AlertDialog open={confirm} onOpenChange={setConfirm}>
                <AlertDialogContent>
                    <AlertDialogHeader>
                        <AlertDialogTitle>Turn face recognition off?</AlertDialogTitle>
                        <AlertDialogDescription>
                            Your people, their learned faces, pins and corrections, and your “not a person” marks are
                            deleted, along with the people trees and the tags they produced. Tags you added yourself
                            stay as ordinary tags. There is no undo.
                        </AlertDialogDescription>
                    </AlertDialogHeader>
                    <AlertDialogFooter>
                        <AlertDialogCancel>Cancel</AlertDialogCancel>
                        <Button variant="destructive" disabled={update.isPending} onClick={() => set(false)}>Turn off</Button>
                    </AlertDialogFooter>
                </AlertDialogContent>
            </AlertDialog>
        </Card>
    )
}

// ---------- Storage (feature 22) ----------

function formatUsage(bytes: number): string {
    return bytes === 0 ? '0 KB' : formatBytes(bytes)
}

function BreakdownRow({label, bytes, swatchClassName}: { label: string; bytes: number; swatchClassName: string }) {
    return (
        <div className="flex items-center justify-between text-sm">
            <span className="flex items-center gap-2 text-muted-foreground">
                <span className={cn('h-2.5 w-2.5 shrink-0 rounded-sm', swatchClassName)}/>
                {label}
            </span>
            <span className="tabular-nums">{formatUsage(bytes)}</span>
        </div>
    )
}

function StorageCard() {
    const navigate = useNavigate()
    const {data: storage, isLoading} = useStorage()

    if (isLoading || !storage) {
        return (
            <Card>
                <CardHeader><CardTitle>Storage</CardTitle></CardHeader>
                <CardContent><Skeleton className="h-24 w-full"/></CardContent>
            </Card>
        )
    }

    const {quota_bytes, used_bytes, breakdown, reclaimable_trash_bytes, usage_ratio, warn_level} = storage
    const pct = quota_bytes && quota_bytes > 0 ? Math.min(100, Math.round((usage_ratio ?? 0) * 100)) : 0

    return (
        <Card>
            <CardHeader>
                <CardTitle className="flex items-center gap-2"><HardDrive className="h-4 w-4"/>Storage</CardTitle>
            </CardHeader>
            <CardContent className="space-y-5">
                <div className="space-y-1.5">
                    <div className="flex items-center justify-between text-sm">
                        <span>
                            <span className="font-medium tabular-nums">{formatUsage(used_bytes)}</span>
                            {quota_bytes && quota_bytes > 0 ? (
                                <span className="text-muted-foreground"> of {formatBytes(quota_bytes)} used</span>
                            ) : (
                                <span className="text-muted-foreground"> used · unlimited</span>
                            )}
                        </span>
                        {quota_bytes && quota_bytes > 0 && <span className="tabular-nums text-muted-foreground">{pct}%</span>}
                    </div>
                    <StorageBar breakdown={breakdown} quotaBytes={quota_bytes} usedBytes={used_bytes} className="rounded-full"/>
                    {warn_level === 'full' && (
                        <p className="text-xs text-destructive">Storage is full. free up space (or empty your trash) before uploading more.</p>
                    )}
                    {warn_level === 'critical' && (
                        <p className="text-xs text-amber-600 dark:text-amber-500">You are almost out of space.</p>
                    )}
                </div>

                <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2 sm:gap-x-8">
                    <BreakdownRow label="Originals" bytes={breakdown.originals_bytes} swatchClassName={STORAGE_SEGMENT_CLASS.originals}/>
                    <BreakdownRow label="Versions" bytes={breakdown.versions_bytes} swatchClassName={STORAGE_SEGMENT_CLASS.versions}/>
                    <BreakdownRow label="Trashed originals" bytes={breakdown.originals_trashed_bytes}
                                  swatchClassName={STORAGE_SEGMENT_CLASS.trashed}/>
                    <BreakdownRow label="Trashed versions" bytes={breakdown.versions_trashed_bytes} swatchClassName={STORAGE_SEGMENT_CLASS.trashed}/>
                </div>

                {reclaimable_trash_bytes > 0 && (
                    <div className="flex items-center justify-between rounded-md border border-border bg-muted/30 px-3 py-2">
                        <span className="text-sm text-muted-foreground">
                            Empty your trash to reclaim{' '}
                            <span className="font-medium text-foreground">{formatBytes(reclaimable_trash_bytes)}</span>
                        </span>
                        <Button variant="outline" size="sm" className="h-7 gap-1.5" onClick={() => navigate('/?trash=only')}>
                            <Trash2 className="h-3.5 w-3.5"/>Open trash
                        </Button>
                    </div>
                )}
            </CardContent>
        </Card>
    )
}

// ---------- Invites + invitation graph (feature 23 §6) ----------

function InvitesCard() {
    const {data: invites, isLoading} = useInvites()
    const {data: info} = useRegistrationInfo()
    const {data: graph} = useInvitations()
    const {mint, revoke} = useInviteMutations()
    const isAdmin = useAuthStore((s) => s.user?.is_admin ?? false)
    const canMint = info ? info.mode !== 'admin_invite' || isAdmin : false
    const open = info?.mode === 'open'

    return (
        <Card>
            <CardHeader>
                <CardTitle className="flex items-center gap-2">
                    <Ticket className="h-4 w-4"/>
                    {open ? 'Referral link' : 'Invites'}
                </CardTitle>
            </CardHeader>
            <CardContent className="space-y-5">
                <InvitesManager
                    invites={invites}
                    isLoading={isLoading}
                    mode={info?.mode}
                    canMint={canMint}
                    onMint={(body) => mint.mutateAsync({max_uses: body.max_uses, expires_in_days: body.expires_in_days})}
                    onRevoke={async (code) => {
                        try {
                            await revoke.mutateAsync(code)
                            toast.success('Revoked')
                        } catch (e) {
                            toast.error('Could not revoke', {description: apiErrorMessage(e)})
                        }
                    }}
                />

                {/* Invited people — shown in the same card. */}
                {graph && (graph.invited_by || graph.invited.length > 0) && (
                    <div className="space-y-2 border-t border-border/60 pt-4 text-sm">
                        {graph.invited_by && (
                            <p className="flex items-center gap-1.5 text-muted-foreground">
                                <Users className="h-4 w-4"/> Invited by <span className="font-medium text-foreground">@{graph.invited_by}</span>
                            </p>
                        )}
                        {graph.invited.length > 0 && (
                            <div>
                                <p className="mb-1 text-muted-foreground">You brought
                                    in {graph.invited.length} {graph.invited.length === 1 ? 'person' : 'people'}:</p>
                                <div className="flex flex-wrap gap-1.5">
                                    {graph.invited.map((u) => <span key={u} className="rounded-full bg-muted px-2 py-0.5 text-xs">@{u}</span>)}
                                </div>
                            </div>
                        )}
                    </div>
                )}
            </CardContent>
        </Card>
    )
}

// ---------- Page ----------

export default function SettingsPage() {
    return (
        <div className="h-full overflow-y-auto p-6">
            <div className="mx-auto max-w-2xl space-y-6">
                <h1 className="text-xl font-semibold">Profile</h1>
                <AccountCard/>
                <FacesCard/>
                <StarterCard/>
                <AdvancedCard/>
                <StorageCard/>
                <InvitesCard/>
            </div>
        </div>
    )
}
