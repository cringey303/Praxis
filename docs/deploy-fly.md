# Deploying Praxis: Fly.io + Neon

| Part | Host |
|---|---|
| Website | Vercel |
| API | Fly.io (`apps/api/fly.toml`) |
| Database | Neon |
| Images | Cloudflare R2 |

Do the steps in order. Old data has to go in **before** the API's first start,
because the API creates its tables when it boots.

## 1. Database (Neon)

1. Make a project at [neon.com](https://neon.com): **Postgres 17**, region
   **AWS US East 1 (N. Virginia)**, so it sits next to the API.
2. Click **Connect**, turn **connection pooling off**, and copy the URL. The host
   must not contain `-pooler`.

### Bringing over the old Railway data

Skip this if the Railway database is gone or you don't need it. You'll start
with an empty site.

In Railway, open the Postgres service, then Variables, and copy
`DATABASE_PUBLIC_URL`. The internal URL only works inside Railway. Then:

```bash
pg_dump -Fc -d "RAILWAY_PUBLIC_URL" -f ~/praxis-backup.dump
```

```bash
pg_restore --no-owner --no-privileges --exit-on-error -d "NEON_URL" ~/praxis-backup.dump
```

Keep the dump: it's your backup, and it holds user data, so don't commit it.

## 2. API (Fly.io)

```bash
brew install flyctl
```

```bash
fly auth login
```

Run the rest from `apps/api`:

```bash
fly apps create joinpraxis-api
```

If the name is taken, choose another and change `app` in `fly.toml` to match.

Create `apps/api/fly-secrets.env` (`*.env` is gitignored). The values are in
your Railway variables if you still have them, or in `apps/api/.env`:

```
DATABASE_URL=
GOOGLE_CLIENT_ID=
GOOGLE_CLIENT_SECRET=
GITHUB_CLIENT_ID=
GITHUB_CLIENT_SECRET=
R2_ACCOUNT_ID=
R2_ACCESS_KEY_ID=
R2_SECRET_ACCESS_KEY=
R2_BUCKET_NAME=
R2_PUBLIC_URL=
RESEND_API_KEY=
```

- `DATABASE_URL` is the **Neon** URL.
- Local Google/GitHub keys may be different apps from the production ones. A
  GitHub OAuth app only has one callback URL, so production needs its own.
- Don't add `FRONTEND_URL` or the `*_REDIRECT_URL`s from `.env`. Those point at
  localhost, and a secret overrides the right value in `fly.toml`.
- Don't change `WEBAUTHN_RP_ID` in `fly.toml`: it breaks existing passkeys.

```bash
fly secrets import --stage < fly-secrets.env
```

```bash
fly deploy --ha=false
```

`--ha=false` keeps it to one machine. The default is two, which costs double.
Use the flag on the first deploy especially, and check with `fly status`.

Decline a dedicated IPv4 if asked: it costs extra and isn't needed.

Check it (use your app name). It should say `Hey, it's Praxis API!!!!`:

```bash
curl https://joinpraxis-api.fly.dev/
```

Then delete `fly-secrets.env`.

## 3. Login callbacks

These must be listed in the production apps:

- Google Cloud Console: `https://www.joinpraxis.me/api/auth/google/callback`
- GitHub OAuth app: `https://www.joinpraxis.me/api/auth/github/callback`

## 4. Website (Vercel)

In the project's environment variables (Production), set:

```
API_URL=https://joinpraxis-api.fly.dev
NEXT_PUBLIC_API_URL=/api
```

`API_URL` has no trailing slash. Both are read at build time, so **redeploy**
afterwards. Pushing the latest code to `main` does that if Vercel deploys from it.

## 5. Check the real site

Sign up, verify the email, upload an image, and log in with Google and GitHub.

To make yourself admin, from `apps/api`:

```bash
DATABASE_URL="NEON_URL" cargo run --bin make_admin -- your_username
```

## Day to day

- API changes deploy by themselves: pushing them to `main` runs
  `.github/workflows/deploy-api.yml`, which tests the API and then deploys it.
  To deploy by hand, run `fly deploy --ha=false` from `apps/api`.
- The workflow uses the `FLY_API_TOKEN` secret in the GitHub repo, which lasts a
  year. To replace it, run this from the repo root:
  `fly tokens create deploy -a joinpraxis-api -n github-actions -x 8760h | gh secret set FLY_API_TOKEN`
- Logs: `fly logs`
- After changing Rust dependencies, run `cp Cargo.lock apps/api/Cargo.lock` from
  the repo root, or the image build stops with a lockfile error.
- Migrations run by themselves when the API starts.

## Staying free

One 256 MB machine is about $2.19/month, inside Fly's $5 monthly credit. Going
over the credit is billed to your card, so look at the Fly billing page now and
then. Neon's free plan sleeps after 5 idle minutes; the next request is slower.
