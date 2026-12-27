import {useEffect, useState} from 'react'
import {useForm} from 'react-hook-form'
import {zodResolver} from '@hookform/resolvers/zod'
import {useQueryClient} from '@tanstack/react-query'
import {Link, useLocation, useNavigate} from 'react-router-dom'
import {KeyRound, Loader2, TriangleAlert} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {Card, CardContent, CardDescription, CardHeader, CardTitle} from '@/components/ui/card'
import {AccountFields} from '@/components/auth/AccountFields'
import {InstanceHealthWarning} from '@/components/common/InstanceHealthWarning'
import {Notice} from '@/components/common/Notice'
import {useInstanceInfo} from '@/hooks/useInstanceInfo'
import {APP_BASE, GLOBAL_DOMAIN, NOT_A_LOGIN, originFor, setFormInstance} from '@/lib/constants'
import {type AccountForm, accountFormSchema} from '@/lib/schemas'
import {isOwnServer, parseSetupLink, sameServer, type SetupLink} from '@/lib/setupLink'
import {login, setupServer} from '@/api/auth'
import {apiErrorMessage, errorStatus, isDemoReadOnly} from '@/api/client'

/** First setup (feature 43 §5.3): the link in the server's logs creates its administrator. */
export default function SetupPage() {
    const navigate = useNavigate()
    const queryClient = useQueryClient()
    const {hash} = useLocation()
    const [link, setLink] = useState<SetupLink | null>(null)
    /** The person typed the address of the link's server, which is not this app's own. */
    const [confirmed, setConfirmed] = useState(false)
    const [problem, setProblem] = useState<'used' | 'rejected' | null>(null)

    const open = (next: SetupLink) => {
        setLink(next)
        setConfirmed(false)
        setProblem(null)
    }
    const fromHash = parseSetupLink(hash)
    if (fromHash && fromHash.token !== link?.token) open(fromHash)
    // The token leaves the address bar and the history once read.
    useEffect(() => {
        if (hash) navigate('/setup', {replace: true})
    }, [hash, navigate])

    // A bare token means this app's own server; behind a resolver only the full link names the backend.
    const own = useInstanceInfo(link ? originFor(GLOBAL_DOMAIN) : null)
    // Anyone can craft a link: one for a foreign server shows no form and sends it nothing until confirmed (feature 43 §5.3).
    const foreign = link?.server && !confirmed && !isOwnServer(link.server, own.data?.api_url) ? link.server : null
    const server = foreign ? undefined : link?.server ?? (own.data?.is_resolver === false ? own.data.api_url : undefined)
    const serverName = server && <span className="break-words font-medium text-foreground">{server.replace(/^https?:\/\//, '')}</span>

    const {register, handleSubmit, formState: {errors, isSubmitting}} = useForm<AccountForm>({
        resolver: zodResolver(accountFormSchema),
        defaultValues: {username: '', display_name: '', email: '', password: ''},
    })

    const create = async (values: AccountForm) => {
        let account
        try {
            account = await setupServer(server!, {...values, token: link!.token})
        } catch (error) {
            const status = errorStatus(error)
            if (status === 410) {
                queryClient.removeQueries({queryKey: ['registration-info']})
                setProblem('used')
            } else if (status === 403 && !isDemoReadOnly(error)) {
                setProblem('rejected')
                setLink(null)
            } else toast.error('Setup failed', {description: apiErrorMessage(error)})
            return
        }
        queryClient.clear()
        try {
            await login(account.username, values.password, account.global_domain)
            toast.success('Administrator created')
            navigate('/', {replace: true})
        } catch (error) {
            // The account exists: the login form takes over.
            setFormInstance(account.global_domain)
            toast.error('Administrator created, but signing in failed', {description: apiErrorMessage(error)})
            navigate('/login', {replace: true})
        }
    }

    return (
        <div className="flex min-h-dvh items-center justify-center bg-background p-6">
            <Card className="w-full max-w-md">
                <CardHeader className="space-y-1">
                    <CardTitle className="text-2xl">Set up your server</CardTitle>
                    <CardDescription>
                        {server && problem !== 'used' ? (
                            <>Create the administrator of {serverName}.</>
                        ) : 'Create the first account of a new Archypix server.'}
                    </CardDescription>
                </CardHeader>
                <CardContent className="space-y-4">
                    {problem === 'used' ? (
                        <>
                            <Notice tone="warning" icon={KeyRound}>
                                This link no longer works, this server already has an account.
                            </Notice>
                            <Button asChild className="w-full"><Link to="/login">Sign in</Link></Button>
                        </>
                    ) : server ? (
                        <form onSubmit={handleSubmit(create)} className="space-y-4" noValidate>
                            <AccountFields register={register} errors={errors}>
                                <InstanceHealthWarning instance={server} origin={server}
                                                       corsHint={`If you run it, add ${APP_BASE.origin} to its CORS_ORIGINS setting.`}/>
                            </AccountFields>
                            <p className="text-xs text-muted-foreground">Your password is sent to {serverName}.</p>
                            <Button type="submit" className="w-full" disabled={isSubmitting}>
                                {isSubmitting && <Loader2 className="mr-2 h-4 w-4 animate-spin"/>}
                                Create the administrator
                            </Button>
                        </form>
                    ) : foreign ? (
                        <ConfirmServer key={foreign} server={foreign} onConfirm={() => setConfirmed(true)}/>
                    ) : (
                        <>
                            {problem === 'rejected' && (
                                <Notice tone="error" icon={KeyRound}>
                                    The server refused this link. Use the latest one in its logs: each restart replaces it.
                                </Notice>
                            )}
                            {own.data?.is_resolver && (
                                <Notice tone="error" icon={KeyRound}>
                                    Several servers share {GLOBAL_DOMAIN}: paste the whole link, which names the right one.
                                </Notice>
                            )}
                            {own.isError && <Notice tone="error" icon={KeyRound}>{apiErrorMessage(own.error)}</Notice>}
                            <PasteLink onLink={open} loading={own.isLoading}/>
                        </>
                    )}
                </CardContent>
            </Card>
        </div>
    )
}

/** Asks for the address of a foreign link's server, without showing it: the person has to know it. */
function ConfirmServer({server, onConfirm}: { server: string; onConfirm: () => void }) {
    const [typed, setTyped] = useState('')
    const [mismatch, setMismatch] = useState(false)
    return (
        <form className="space-y-4" onSubmit={(e) => {
            e.preventDefault()
            if (sameServer(typed, server)) onConfirm()
            else setMismatch(true)
        }}>
            <Notice tone="warning" icon={TriangleAlert}>
                This link is for a server other than {GLOBAL_DOMAIN}, the one of this web app. To continue, type the address of
                your own server.
            </Notice>
            <div className="space-y-1.5">
                <Label htmlFor="server-address">Address of your server</Label>
                <Input id="server-address" {...NOT_A_LOGIN} inputMode="url" autoCapitalize="none" spellCheck={false} value={typed}
                       onChange={(e) => {
                           setTyped(e.target.value)
                           setMismatch(false)
                       }}/>
                {mismatch
                    ? <p className="text-xs text-destructive">This link is not for that server. Do not use it if someone sent it to you.</p>
                    : <p className="text-xs text-muted-foreground">The one of its backend: <code>BACK_DOMAIN</code> in its configuration.</p>}
            </div>
            <Button type="submit" className="w-full" disabled={!typed.trim() || mismatch}>Continue</Button>
        </form>
    )
}

function PasteLink({onLink, loading}: { onLink: (link: SetupLink) => void; loading: boolean }) {
    const [text, setText] = useState('')
    const parsed = parseSetupLink(text)
    return (
        <form className="space-y-2" onSubmit={(e) => {
            e.preventDefault()
            if (parsed) onLink(parsed)
        }}>
            <Label htmlFor="setup-link">Setup link</Label>
            <div className="flex gap-2">
                <Input id="setup-link" {...NOT_A_LOGIN} value={text} onChange={(e) => setText(e.target.value)} spellCheck={false}
                       placeholder="https://…/setup#server=…" className="font-mono text-xs"/>
                <Button type="submit" disabled={!parsed || loading}>
                    {loading && <Loader2 className="mr-2 h-4 w-4 animate-spin"/>}
                    Continue
                </Button>
            </div>
            <p className="text-xs text-muted-foreground">
                A new server prints it in its logs when it starts (<code>docker compose logs</code>), until it has an account.
                Paste the link or only its token.
            </p>
        </form>
    )
}
