export type ForkParentReader = (input: { cwd: string; threadId?: string }) => Promise<{ repository: string; parent: string | null; parentRemote?: string | undefined }>;
