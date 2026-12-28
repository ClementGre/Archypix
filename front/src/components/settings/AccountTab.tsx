import {useMemo} from 'react'
import {KeyRound, Loader2, UserCog} from 'lucide-react'
import {toast} from 'sonner'
import {notify} from '@/stores/history'
import axios from 'axios'
import {useForm} from 'react-hook-form'
import {zodResolver} from '@hookform/resolvers/zod'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {NOT_A_LOGIN} from '@/lib/constants'
import {useAuthStore} from '@/stores/auth'
import {apiErrorMessage} from '@/api/client'
import {changePassword} from '@/api/auth'
import {useUpdateProfile} from '@/hooks/useSettings'
import {useDraft} from '@/hooks/useSettingsDraft'
import {type ChangePasswordForm, changePasswordFormSchema} from '@/lib/schemas'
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
            onSuccess: () => notify('Changes saved'),
            onError: (e) => toast.error('Could not save changes', {description: apiErrorMessage(e)}),
        })
    }

    return (
        <>
            <SettingsSection icon={UserCog} title="Profile">
                <div className="text-sm text-muted-foreground">
                    <span className="font-mono">@{user?.username ?? '…'}:{instance ?? '…'}</span>
                </div>
                <div className="grid gap-4 sm:grid-cols-2">
                    <div className="space-y-1.5">
                        <Label htmlFor="display_name">Display name</Label>
                        <Input id="display_name" {...NOT_A_LOGIN} value={draft?.display_name ?? ''} onChange={(e) => set({display_name: e.target.value})}/>
                    </div>
                    <div className="space-y-1.5">
                        <Label htmlFor="email">Email</Label>
                        <Input id="email" type="email" {...NOT_A_LOGIN} value={draft?.email ?? ''} onChange={(e) => set({email: e.target.value})}/>
                    </div>
                </div>
                <SaveBar dirty={dirty} busy={updateProfile.isPending} onSave={save} onDiscard={discard}/>
            </SettingsSection>
            <ChangePasswordSection/>
        </>
    )
}

const PASSWORD_FIELDS = [
    {name: 'current_password', label: 'Current password', autoComplete: 'current-password'},
    {name: 'new_password', label: 'New password', autoComplete: 'new-password'},
    {name: 'confirm', label: 'Confirm new password', autoComplete: 'new-password'},
] as const

function ChangePasswordSection() {
    const username = useAuthStore((s) => s.user?.username ?? '')
    const {register, handleSubmit, reset, setError, formState: {errors, isSubmitting}} = useForm<ChangePasswordForm>({
        resolver: zodResolver(changePasswordFormSchema),
        defaultValues: {current_password: '', new_password: '', confirm: ''},
    })

    const onSubmit = async ({current_password, new_password}: ChangePasswordForm) => {
        try {
            await changePassword({current_password, new_password})
            reset()
            notify('Password changed; your other sessions are signed out')
        } catch (e) {
            const status = axios.isAxiosError(e) ? e.response?.status : undefined
            const field = status === 400 ? 'new_password' : status === 403 ? 'current_password' : 'root'
            setError(field, {message: apiErrorMessage(e)})
        }
    }

    return (
        <SettingsSection icon={KeyRound} title="Change password">
            <form onSubmit={handleSubmit(onSubmit)} className="max-w-sm space-y-4" noValidate>
                {/* Tells password managers whose password this is. */}
                <input type="text" name="username" autoComplete="username" value={username} readOnly tabIndex={-1}
                       aria-hidden className="sr-only"/>
                {PASSWORD_FIELDS.map(({name, label, autoComplete}) => (
                    <div key={name} className="space-y-1.5">
                        <Label htmlFor={name}>{label}</Label>
                        <Input id={name} type="password" autoComplete={autoComplete} {...register(name)}/>
                        {errors[name] && <p className="text-xs text-destructive">{errors[name].message}</p>}
                    </div>
                ))}
                {errors.root && <p className="text-xs text-destructive">{errors.root.message}</p>}
                <Button type="submit" disabled={isSubmitting}>
                    {isSubmitting && <Loader2 className="mr-2 h-4 w-4 animate-spin"/>}
                    Change password
                </Button>
            </form>
        </SettingsSection>
    )
}
