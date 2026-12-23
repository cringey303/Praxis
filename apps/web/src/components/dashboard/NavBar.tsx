'use client';
import Link from 'next/link';
import { usePathname } from 'next/navigation';
import { useState } from 'react';
import { Sidebar } from './Sidebar';
import { getProfileImageUrl } from '@/lib/utils';
import { Avatar, AvatarFallback, AvatarImage } from '@/components/ui/avatar';
import { Button } from '@/components/ui/button';


interface User {
    display_name: string;
    username: string;
    avatar_url?: string;
    verified?: boolean;
    email?: string;
    role?: string;
}

interface NavBarProps {
    user: User | null;
    isLoading?: boolean;
    onLogout: () => void;
    isLoggingOut: boolean;
}

export function NavBar({ user, isLoading = false, onLogout, isLoggingOut }: NavBarProps) {
    const [sidebarOpen, setSidebarOpen] = useState(false);
    const [resendStatus, setResendStatus] = useState<'idle' | 'sending' | 'sent' | 'error'>('idle');
    const pathname = usePathname();

    // close sidebar when pathname changes
    const [lastPathname, setLastPathname] = useState(pathname);
    if (pathname !== lastPathname) {
        setLastPathname(pathname);
        setSidebarOpen(false);
    }

    const handleResendEmail = async () => {
        if (!user?.email) return;
        setResendStatus('sending');
        try {
            const res = await fetch(`${process.env.NEXT_PUBLIC_API_URL || 'http://localhost:8080'}/auth/resend-verification`, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ email: user.email }),
            });
            if (res.ok) {
                setResendStatus('sent');
                setTimeout(() => setResendStatus('idle'), 5000);
            } else {
                setResendStatus('error');
            }
        } catch {
            setResendStatus('error');
        }
    };

    return (
        <>
            {user && user.verified === false && (
                <div className="bg-primary/10 border-b border-primary/20 px-4 py-2 text-sm text-primary">
                    <div className="flex items-center justify-center gap-2">
                        <span>Please verify your email address to access all features.</span>
                        <Button
                            variant="link"
                            size="sm"
                            onClick={handleResendEmail}
                            disabled={resendStatus === 'sending' || resendStatus === 'sent'}
                            className="p-0 text-primary underline hover:no-underline font-medium h-auto"
                        >
                            {resendStatus === 'sending' ? 'Sending...' :
                                resendStatus === 'sent' ? 'Email Sent!' :
                                    resendStatus === 'error' ? 'Error (Try Again)' :
                                        'Resend Email'}
                        </Button>
                    </div>
                </div>
            )}
            <header className="sticky top-0 z-40 w-full border-b border-border/50 bg-background/80 backdrop-blur-xl supports-backdrop-filter:bg-background/60">
                <div className="w-full px-3">
                    <div className="flex h-16 items-center justify-between">
                        {/* Logo Area */}
                        <Link href="/dashboard" className="flex items-center gap-2 hover:opacity-80 transition-opacity">
                            <div className="h-8 w-8 rounded-lg bg-primary text-primary-foreground flex items-center justify-center font-bold text-xl shadow-sm">
                                P
                            </div>
                            <span className="text-xl font-bold tracking-tight text-foreground/90">Praxis</span>
                        </Link>

                        {/* Desktop Navigation */}
                        {user && (
                            <nav className="hidden md:flex items-center gap-6 h-full">
                                <Link
                                    href="/dashboard"
                                    className={`flex items-end pb-3 h-full px-1 text-sm font-medium border-b-2 transition-colors ${pathname === '/dashboard'
                                        ? 'border-primary text-primary'
                                        : 'border-transparent text-muted-foreground hover:text-foreground'
                                        }`}
                                >
                                    Dashboard
                                </Link>
                                <Link
                                    href={`/${user.username}`}
                                    className={`flex items-end pb-3 h-full px-1 text-sm font-medium border-b-2 transition-colors ${pathname === `/${user.username}`
                                        ? 'border-primary text-primary'
                                        : 'border-transparent text-muted-foreground hover:text-foreground'
                                        }`}
                                >
                                    Profile
                                </Link>
                                <Link
                                    href="/settings/profile"
                                    className={`flex items-end pb-3 h-full px-1 text-sm font-medium border-b-2 transition-colors ${pathname.startsWith('/settings')
                                        ? 'border-primary text-primary'
                                        : 'border-transparent text-muted-foreground hover:text-foreground'
                                        }`}
                                >
                                    Settings
                                </Link>
                                {user.role === 'admin' && (
                                    <Link
                                        href="/admin"
                                        className={`flex items-end pb-3 h-full px-1 text-sm font-medium border-b-2 transition-colors ${pathname.startsWith('/admin')
                                            ? 'border-primary text-primary'
                                            : 'border-transparent text-muted-foreground hover:text-foreground'
                                            }`}
                                    >
                                        Admin
                                    </Link>
                                )}
                            </nav>
                        )}

                        {/* Right Area: User Profile */}
                        {isLoading ? (
                            // Loading state skeleton
                            <div className="flex items-center gap-4 animate-pulse">
                                <div className="hidden sm:block space-y-2">
                                    <div className="h-3 w-20 bg-muted rounded"></div>
                                    <div className="h-2 w-16 bg-muted rounded ml-auto"></div>
                                </div>
                                <div className="h-10 w-10 rounded-full bg-muted"></div>
                            </div>
                        ) : user ? (
                            <div className="flex items-center gap-1">
                                <div className="hidden sm:flex flex-col items-end mr-2">
                                    <span className="text-sm font-medium leading-none">{user.display_name}</span>
                                    <span className="text-xs text-muted-foreground mt-1">@{user.username}</span>
                                </div>
                                <Button
                                    variant="ghost"
                                    size="icon"
                                    onClick={() => setSidebarOpen(true)}
                                    className="relative h-10 w-10 rounded-full border border-border bg-secondary flex items-center justify-center overflow-hidden hover:ring-2 hover:ring-ring hover:ring-offset-2 transition-all p-0"
                                    aria-label="Open profile menu"
                                >
                                    <Avatar className="h-full w-full">
                                        <AvatarImage src={getProfileImageUrl(user.avatar_url)} alt={user.username} className="object-cover" />
                                        <AvatarFallback>{user.display_name?.[0]?.toUpperCase() || '?'}</AvatarFallback>
                                    </Avatar>
                                </Button>
                            </div>
                        ) : (
                            // Guest state
                            <div className="flex items-center gap-4">
                                <Link
                                    href="/login"
                                    className="text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
                                >
                                    Log in
                                </Link>
                                <Link
                                    href="/signup"
                                    className="hidden sm:flex items-center justify-center rounded-md bg-primary px-4 py-2 text-sm font-medium text-primary-foreground shadow hover:bg-primary/90 transition-colors"
                                >
                                    Sign up
                                </Link>
                            </div>
                        )}
                    </div>
                </div>
            </header>

            <Sidebar
                user={user}
                isOpen={sidebarOpen}
                onClose={() => setSidebarOpen(false)}
                onLogout={onLogout}
                isLoggingOut={isLoggingOut}
            />
        </>
    );
}
