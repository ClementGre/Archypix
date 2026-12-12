import {useMemo} from 'react'
import {UserCog} from 'lucide-react'
import {toast} from 'sonner'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {useAuthStore} from '@/stores/auth'
import {apiErrorMessage} from '@/api/client'
import {useUpdateProfile} from '@/hooks/useSettings'
import {useDraft} from '@/hooks/useSettingsDraft'
import {SaveBar, SettingsSection} from './form'

export function AccountTab() {
    const user = useAuthStore((s) => s.user)
    const instance = useAuthStore((s) => s.instance)
    const updateProfile = useUpdateProfile()
    const source = useMemo(() => user ? {display_name: user.display_name, email: user.email} : undefined, [user])
    const {draft, set, dirty, discard} = useDraft(source)

    const save = () => {
        if (!draft) return
        if (!draft.display_name.trim()) return void toast.error('Display name is required')
        if (!/.+@.+\..+/.test(draft.email)) return void toast.error('A valid email is required')
        updateProfile.mutate({display_name: draft.display_name.trim(), email: draft.email.trim()}, {
            onSuccess: () => toast.success('Changes saved'),
            onError: (e) => toast.error('Could not save changes', {description: apiErrorMessage(e)}),
        })
    }

    return (
        <SettingsSection icon={UserCog} title="Profile">
            <div className="text-sm text-muted-foreground">
                <span className="font-mono">@{user?.username ?? '…'}:{instance ?? '…'}</span>
            </div>
            <div className="grid gap-4 sm:grid-cols-2">
                <div className="space-y-1.5">
                    <Label htmlFor="display_name">Display name</Label>
                    <Input id="display_name" value={draft?.display_name ?? ''} onChange={(e) => set({display_name: e.target.value})}/>
                </div>
                <div className="space-y-1.5">
                    <Label htmlFor="email">Email</Label>
                    <Input id="email" type="email" value={draft?.email ?? ''} onChange={(e) => set({email: e.target.value})}/>
                </div>
            </div>
            <SaveBar dirty={dirty} busy={updateProfile.isPending} onSave={save} onDiscard={discard}/>
        </SettingsSection>
    )
}
