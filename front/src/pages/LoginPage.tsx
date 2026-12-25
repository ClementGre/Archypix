import {useEffect} from 'react'
import {useForm} from 'react-hook-form'
import {zodResolver} from '@hookform/resolvers/zod'
import {useQueryClient} from '@tanstack/react-query'
import {Link, useNavigate} from 'react-router-dom'
import {Loader2} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {Card, CardContent, CardDescription, CardHeader, CardTitle} from '@/components/ui/card'
import {AccountField} from '@/components/auth/AccountField'
import {SetupPendingNotice} from '@/components/auth/SetupPendingNotice'
import {InstanceHealthWarning} from '@/components/common/InstanceHealthWarning'
import {Logo} from '@/components/common/Logo'
import {MenuLinksFooter} from '@/components/common/MenuLinks'
import {getFormInstance, GLOBAL_DOMAIN, originFor, setFormInstance} from '@/lib/constants'
import {useInstanceInfo} from '@/hooks/useInstanceInfo'
import {useRegistrationInfo} from '@/hooks/useInvites'
import {useDebouncedValue} from '@/hooks/useDebouncedValue'
import {useReturnTo} from '@/hooks/useReturnTo'
import {type LoginForm, loginFormSchema, splitHandle} from '@/lib/schemas'
import {login} from '@/api/auth'
import {apiErrorMessage} from '@/api/client'

export default function LoginPage() {
    const navigate = useNavigate()
    const queryClient = useQueryClient()
    const {from, state} = useReturnTo()

    const {
        register,
        handleSubmit,
        watch,
        getValues,
        setValue,
        formState: {errors, isSubmitting},
    } = useForm<LoginForm>({
        resolver: zodResolver(loginFormSchema),
        defaultValues: {username: '', instance: getFormInstance(), password: ''},
    })

    const username = watch('username')
    const instance = watch('instance')
    const {domain} = splitHandle(username, instance)

    // Persist the chosen instance so login and register stay in sync.
    useEffect(() => setFormInstance(instance), [instance])

    // A demo instance prefills its account (feature 42 §8.3); the visitor still clicks Sign in.
    const settledInstance = useDebouncedValue(domain || GLOBAL_DOMAIN, 400)
    const demo = useInstanceInfo(originFor(settledInstance)).data?.demo
    const setupPending = useRegistrationInfo(settledInstance).data?.setup_pending
    useEffect(() => {
        if (!demo || getValues('username') || getValues('password')) return
        setValue('username', demo.username)
        setValue('password', demo.password)
    }, [demo, getValues, setValue])

    const signIn = async (values: LoginForm) => {
        try {
            const {name, domain} = splitHandle(values.username, values.instance)
            await login(name, values.password, domain)
            // Start from a clean cache so no stale data from a prior session leaks in.
            queryClient.clear()
            navigate(from, {replace: true})
        } catch (error) {
            toast.error('Login failed', {description: apiErrorMessage(error)})
        }
    }

    return (
        <div className="flex min-h-dvh flex-col items-center justify-center bg-background p-6">
            <Card className="w-full max-w-md">
                <CardHeader className="space-y-1">
                    <CardTitle className={"flex justify-center"}>
                        <Logo className={"h-10"}/>
                    </CardTitle>
                    <CardDescription className={"flex justify-center"}>Sign in to your photo library.</CardDescription>
                </CardHeader>
                <CardContent className="space-y-4">
                    {setupPending && <SetupPendingNotice/>}
                    <form onSubmit={handleSubmit(signIn)} className="space-y-4" noValidate>
                        <AccountField
                            username={register('username')}
                            instance={{field: register('instance'), value: instance}}
                            isHandle={username.includes(':')}
                            error={errors.username?.message ?? errors.instance?.message}
                        />

                        <InstanceHealthWarning instance={domain}/>

                        <div className="space-y-1.5">
                            <Label htmlFor="password">Password</Label>
                            <Input id="password" type="password" autoComplete="current-password" {...register('password')} />
                            {errors.password && <p className="text-xs text-destructive">{errors.password.message}</p>}
                        </div>

                        <Button type="submit" className="w-full" disabled={isSubmitting}>
                            {isSubmitting && <Loader2 className="mr-2 h-4 w-4 animate-spin"/>}
                            Sign in
                        </Button>
                    </form>

                    <p className="text-center text-sm text-muted-foreground">
                        No account?{' '}
                        <Link to="/register" state={state} className="text-primary hover:underline">
                            Create one
                        </Link>
                    </p>
                </CardContent>
            </Card>
            <MenuLinksFooter/>
        </div>
    )
}
