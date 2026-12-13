import {useEffect, useState} from 'react'
import {useForm} from 'react-hook-form'
import {zodResolver} from '@hookform/resolvers/zod'
import {useQueryClient} from '@tanstack/react-query'
import {Link, useLocation, useNavigate} from 'react-router-dom'
import {Loader2, Pencil} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {Card, CardContent, CardDescription, CardHeader, CardTitle} from '@/components/ui/card'
import {InstanceHealthWarning} from '@/components/common/InstanceHealthWarning'
import {Logo} from '@/components/common/Logo'
import {MenuLinksFooter} from '@/components/common/MenuLinks'
import {cn} from '@/lib/utils'
import {getFormInstance, GLOBAL_DOMAIN, originFor, setFormInstance} from '@/lib/constants'
import {useInstanceInfo} from '@/hooks/useInstanceInfo'
import {useDebouncedValue} from '@/hooks/useDebouncedValue'
import {type LoginForm, loginFormSchema} from '@/lib/schemas'
import {login} from '@/api/auth'
import {apiErrorMessage} from '@/api/client'

export default function LoginPage() {
    const navigate = useNavigate()
    const location = useLocation()
    const queryClient = useQueryClient()
    // The query survives too (e.g. `?received=` from the share sheet, feature 41 §5.4).
    const back = (location.state as { from?: { pathname: string; search?: string } } | null)?.from
    const from = back ? back.pathname + (back.search ?? '') : '/'

    const [editingInstance, setEditingInstance] = useState(false)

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

    const instance = watch('instance')

    // Persist the chosen instance so login and register stay in sync.
    useEffect(() => setFormInstance(instance), [instance])

    // A demo instance prefills its account (feature 42 §8.3); the visitor still clicks Sign in.
    const settledInstance = useDebouncedValue(instance || GLOBAL_DOMAIN, 400)
    const demo = useInstanceInfo(originFor(settledInstance)).data?.demo
    useEffect(() => {
        if (!demo || getValues('username') || getValues('password')) return
        setValue('username', demo.username)
        setValue('password', demo.password)
    }, [demo, getValues, setValue])

    const signIn = async (values: LoginForm) => {
        try {
            await login(values.username, values.password, values.instance)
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
                <CardContent>
                    <form onSubmit={handleSubmit(signIn)} className="space-y-4" noValidate>
                        {/* Handle field: @username:instance, instance editable on click */}
                        <div className="space-y-1.5">
                            <Label>Account</Label>
                            <div
                                className={cn(
                                    'flex h-10 items-center gap-1 rounded-md border border-input bg-transparent px-3 text-sm',
                                    'focus-within:ring-2 focus-within:ring-ring focus-within:ring-offset-0',
                                )}
                            >
                                <span className="select-none text-muted-foreground">@</span>
                                <input
                                    {...register('username')}
                                    placeholder="username"
                                    autoCapitalize="none"
                                    autoCorrect="off"
                                    spellCheck={false}
                                    className="min-w-0 flex-1 bg-transparent outline-none placeholder:text-muted-foreground"
                                />
                                <span className="select-none text-muted-foreground">:</span>
                                {editingInstance ? (
                                    <input
                                        {...register('instance')}
                                        autoFocus
                                        onBlur={() => setEditingInstance(false)}
                                        spellCheck={false}
                                        autoCapitalize="none"
                                        autoCorrect="off"
                                        className="w-44 bg-transparent text-right text-muted-foreground outline-none"
                                    />
                                ) : (
                                    <button
                                        type="button"
                                        onClick={() => setEditingInstance(true)}
                                        className="inline-flex items-center gap-1 text-muted-foreground transition-colors hover:text-foreground"
                                        title="Change instance"
                                    >
                                        {instance || GLOBAL_DOMAIN}
                                        <Pencil className="h-3 w-3"/>
                                    </button>
                                )}
                            </div>
                            {(errors.username || errors.instance) && (
                                <p className="text-xs text-destructive">
                                    {errors.username?.message ?? errors.instance?.message}
                                </p>
                            )}
                        </div>

                        <InstanceHealthWarning instance={instance}/>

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

                    <p className="mt-4 text-center text-sm text-muted-foreground">
                        No account?{' '}
                        <Link to="/register" className="text-primary hover:underline">
                            Create one
                        </Link>
                    </p>
                </CardContent>
            </Card>
            <MenuLinksFooter/>
        </div>
    )
}
