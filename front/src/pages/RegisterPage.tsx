import {useEffect, useState} from 'react'
import {useForm} from 'react-hook-form'
import {zodResolver} from '@hookform/resolvers/zod'
import {Link, useNavigate, useSearchParams} from 'react-router-dom'
import {Loader2, Ticket} from 'lucide-react'
import {toast} from 'sonner'
import {useQuery} from '@tanstack/react-query'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {Card, CardContent, CardDescription, CardHeader, CardTitle} from '@/components/ui/card'
import {AccountFields} from '@/components/auth/AccountFields'
import {SetupPendingNotice} from '@/components/auth/SetupPendingNotice'
import {InstanceHealthWarning} from '@/components/common/InstanceHealthWarning'
import {Notice} from '@/components/common/Notice'
import {useRegistrationInfo} from '@/hooks/useInvites'
import {useReturnTo} from '@/hooks/useReturnTo'
import {getFormInstance, GLOBAL_DOMAIN, setFormInstance} from '@/lib/constants'
import {type RegisterForm, registerFormSchema} from '@/lib/schemas'
import {login, register as registerUser} from '@/api/auth'
import {previewInvite} from '@/api/invites'
import {apiErrorMessage} from '@/api/client'
import type {InvitePreview} from '@/lib/types'

/** Accept a pasted invite link or a grouped code (`ABC-DEF-GHI`) → the bare lowercase code. */
function normalizeInviteInput(s: string): string {
    const m = s.match(/invite=([A-Za-z0-9-]+)/)
    const raw = m ? m[1] : s
    return raw.replace(/[^A-Za-z0-9]/g, '').toLowerCase()
}

export default function RegisterPage() {
    const navigate = useNavigate()
    const {from, state} = useReturnTo()
    const [searchParams, setSearchParams] = useSearchParams()
    const inviteCode = searchParams.get('invite') ?? undefined

    const [codeInput, setCodeInput] = useState('')

    const {
        register,
        handleSubmit,
        watch,
        formState: {errors, isSubmitting},
    } = useForm<RegisterForm>({
        resolver: zodResolver(registerFormSchema),
        defaultValues: {username: '', instance: getFormInstance(), display_name: '', email: '', password: ''},
    })

    const instance = watch('instance')

    // Preview the invite so we can show "X invited you to join …" (best-effort — a bad code just
    // registers without provenance, the backend re-validates).
    const {data: invite} = useQuery({
        queryKey: ['invite-preview', inviteCode, instance],
        queryFn: () => previewInvite(inviteCode!, instance),
        enabled: !!inviteCode,
        retry: false,
    })

    // The instance's registration mode — to hide the form when it's invite-only and no valid invite.
    const {data: regInfo} = useRegistrationInfo(instance)

    // Invite-only and no valid invite ⇒ the form can't succeed, so show a message instead.
    const inviteRequired = regInfo ? regInfo.mode !== 'open' : false
    const hasValidInvite = !!inviteCode && invite?.valid !== false
    const setupPending = !!regInfo?.setup_pending
    const blocked = setupPending || (inviteRequired && !hasValidInvite)

    // Persist the chosen instance so login and register stay in sync.
    useEffect(() => setFormInstance(instance), [instance])

    const onSubmit = async (values: RegisterForm) => {
        try {
            const {instance: domain, ...payload} = values
            await registerUser({...payload, invite_code: inviteCode}, domain)
            await login(values.username, values.password, domain)
            toast.success('Account created')
            navigate(from, {replace: true})
        } catch (error) {
            toast.error('Registration failed', {description: apiErrorMessage(error)})
        }
    }

    return (
        <div className="flex min-h-dvh items-center justify-center bg-background p-6">
            <Card className="w-full max-w-md">
                <CardHeader className="space-y-1">
                    <CardTitle className="text-2xl">Create account</CardTitle>
                    <CardDescription>
                        Registering on <span className="font-medium text-foreground">{instance || GLOBAL_DOMAIN}</span>.
                    </CardDescription>
                </CardHeader>
                <CardContent className="space-y-4">
                    {setupPending ? <SetupPendingNotice/> : (
                        <InviteNotice code={inviteCode} invite={invite} blocked={blocked} instance={instance || GLOBAL_DOMAIN}/>
                    )}

                    <form onSubmit={handleSubmit(onSubmit)} className="space-y-4" noValidate>
                        {/* The username stays when registration is closed, so that the instance can be switched. */}
                        <AccountFields register={register} errors={errors} usernameOnly={blocked}
                                       instance={{field: register('instance'), value: instance}}>
                            <InstanceHealthWarning instance={instance}/>
                        </AccountFields>

                        {!blocked && (
                            <Button type="submit" className="w-full" disabled={isSubmitting}>
                                {isSubmitting && <Loader2 className="mr-2 h-4 w-4 animate-spin"/>}
                                Create account
                            </Button>
                        )}
                    </form>

                    {/* Blocked: let the user paste an invite link or type the code (ABC-DEF-GHI). */}
                    {blocked && !setupPending && (
                        <div className="space-y-2">
                            <Label htmlFor="invite-code">Have an invite?</Label>
                            <div className="flex gap-2">
                                <Input
                                    id="invite-code"
                                    value={codeInput}
                                    onChange={(e) => setCodeInput(e.target.value)}
                                    onKeyDown={(e) => {
                                        if (e.key === 'Enter') {
                                            e.preventDefault()
                                            const code = normalizeInviteInput(codeInput)
                                            if (code) setSearchParams({invite: code})
                                        }
                                    }}
                                    placeholder="ABC-DEF-GHI"
                                    autoCapitalize="characters"
                                    spellCheck={false}
                                    className="font-mono uppercase tracking-wider placeholder:tracking-wider"
                                />
                                <Button
                                    type="button"
                                    disabled={!normalizeInviteInput(codeInput)}
                                    onClick={() => {
                                        const code = normalizeInviteInput(codeInput)
                                        if (code) setSearchParams({invite: code})
                                    }}
                                >
                                    Continue
                                </Button>
                            </div>
                            <p className="text-xs text-muted-foreground">Paste the invite link or enter the code.</p>
                        </div>
                    )}

                    <p className="text-center text-sm text-muted-foreground">
                        Already have an account?{' '}
                        <Link to="/login" state={state} className="text-primary hover:underline">Sign in</Link>
                    </p>
                </CardContent>
            </Card>
        </div>
    )
}

/** Why registration is closed here, or who invited the visitor. */
function InviteNotice({code, invite, blocked, instance}: {
    code?: string
    invite?: InvitePreview
    blocked: boolean
    instance: string
}) {
    const here = <span className="font-medium">{instance}</span>
    if (blocked && !code) {
        return (
            <Notice tone="warning" icon={Ticket}>
                Registration on {here} is invite-only. You need an invitation link, or switch to another instance.
            </Notice>
        )
    }
    if (!code) return null
    if (invite?.valid === false) {
        return (
            <Notice tone="error" icon={Ticket}>
                This invite link is invalid or has expired
                {blocked
                    ? '. Ask whoever invited you for a fresh one, or switch to another instance.'
                    : ', but registration is open so you can still create an account.'}
            </Notice>
        )
    }
    return (
        <Notice tone="info" icon={Ticket}>
            {invite?.invited_by
                ? <><span className="font-medium">@{invite.invited_by}</span> invited you to join Archypix on {here}. Create an account to get started.</>
                : <>You've been invited to join Archypix on {here}.</>}
        </Notice>
    )
}
