import {z} from 'zod'

// The CSP forbids the `new Function` zod would otherwise compile parsers with.
z.config({jitless: true})

// Zod schemas mirroring API request shapes; double as form validation contracts.

/** Username label rules: backend allows lowercase letters, digits, underscores. */
export const usernameSchema = z
    .string()
    .min(1, 'Username is required')
    .regex(/^[a-z0-9_]+$/, 'Only lowercase letters, digits and underscores')

/** Bare domain like `archypix.test` (no scheme, no path). */
export const domainSchema = z
    .string()
    .min(1, 'Instance is required')
    .regex(/^[a-zA-Z0-9.-]+(:\d+)?$/, 'Enter a valid domain, e.g. archypix.test')

/** The backend's password policy (`validate_password`). */
export const passwordSchema = z.string().min(8, 'Use at least 8 characters')

/** A login also takes a full `name:instance` handle, which is what tells apart two logins saved for one app. */
export function splitHandle(username: string, instance: string): { name: string; domain: string } {
    const [name, domain] = username.trim().replace(/^@/, '').split(/:(.*)/)
    return {name, domain: domain || instance}
}

export const loginFormSchema = z.object({
    username: z.string().refine((v) => usernameSchema.safeParse(splitHandle(v, '').name).success,
        'Only lowercase letters, digits and underscores'),
    instance: domainSchema,
    password: z.string().min(1, 'Password is required'),
})
export type LoginForm = z.infer<typeof loginFormSchema>

export const accountFormSchema = z.object({
    username: usernameSchema,
    display_name: z.string().min(1, 'Display name is required'),
    email: z.email('Enter a valid email address'),
    password: passwordSchema,
})
export type AccountForm = z.infer<typeof accountFormSchema>

export const registerFormSchema = accountFormSchema.extend({instance: domainSchema})
export type RegisterForm = z.infer<typeof registerFormSchema>

export const changePasswordFormSchema = z.object({
    current_password: z.string().min(1, 'Current password is required'),
    new_password: passwordSchema,
    confirm: z.string(),
}).refine((v) => v.new_password === v.confirm, {path: ['confirm'], message: 'Passwords do not match'})
export type ChangePasswordForm = z.infer<typeof changePasswordFormSchema>
