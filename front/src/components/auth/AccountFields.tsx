import type {ComponentProps, ReactNode} from 'react'
import type {UseFormRegisterReturn} from 'react-hook-form'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {AccountField} from '@/components/auth/AccountField'
import {NOT_A_LOGIN} from '@/lib/constants'
import type {AccountForm} from '@/lib/schemas'

/** The fields of a new account (registration, first setup). `usernameOnly` keeps the handle alone, to
 *  switch instance while registration is closed; `children` go under the username. */
export function AccountFields({register, errors, instance, usernameOnly = false, children}: {
    register: (name: keyof AccountForm) => UseFormRegisterReturn
    errors: Partial<Record<keyof AccountForm | 'instance', { message?: string }>>
    instance?: ComponentProps<typeof AccountField>['instance']
    usernameOnly?: boolean
    children?: ReactNode
}) {
    const field = (name: keyof AccountForm, label: string, props: ComponentProps<typeof Input>) => (
        <div className="space-y-1.5">
            <Label htmlFor={name}>{label}</Label>
            <Input id={name} {...props} {...register(name)}/>
            {errors[name] && <p className="text-xs text-destructive">{errors[name].message}</p>}
        </div>
    )
    return (
        <>
            {!usernameOnly && field('display_name', 'Display name', {autoComplete: 'name', placeholder: 'Jane Doe'})}
            {/* Marked, else a manager may save the email as the username. */}
            {!usernameOnly && field('email', 'Email', {
                type: 'email', ...NOT_A_LOGIN, autoComplete: 'email', placeholder: 'jane@example.com',
            })}
            {/* The username comes right before the password: managers save the pair. */}
            <AccountField username={register('username')} instance={instance}
                          error={errors.username?.message ?? errors.instance?.message}/>
            {children}
            {!usernameOnly && field('password', 'Password', {type: 'password', autoComplete: 'new-password'})}
        </>
    )
}
