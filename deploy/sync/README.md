# Deploy Deiden Sync

Self-host the profile/proxy/extension sync backend. This unlocks "Cloud
profile backups" and "Profile Synchronizer" from the upstream pricing page —
everything that Donut Inc. actually publishes as a self-hostable image.

## Quick start (single machine, dev)

```bash
cd deploy/sync
cp .env.example .env
# Fill SYNC_TOKEN, S3_ACCESS_KEY_ID, S3_SECRET_ACCESS_KEY with random values:
openssl rand -hex 32   # SYNC_TOKEN
openssl rand -hex 16   # S3_ACCESS_KEY_ID
openssl rand -hex 32   # S3_SECRET_ACCESS_KEY
# Then edit .env and paste them in.

docker compose up -d
docker compose logs -f sync   # wait for "listening on :3929"
```

In Deiden Browser:

1. Open **Account → Self-hosted** (bottom of the Account page, visible while
   signed out).
2. Server URL: `http://localhost:3929`
3. Sync Token: the exact `SYNC_TOKEN` value from `.env`.
4. Click **Test connection**. Both the sync server and the storage endpoint
   should go green. If storage is red, re-read `S3_PUBLIC_ENDPOINT` — it must
   be an address your laptop can reach, not the compose-internal `s3`.
5. Enable sync on profiles via the per-profile sync toggle.

## Remote VPS (production)

1. Point `storage.yourdomain.com` and `sync.yourdomain.com` DNS A/AAAA records
   at the VPS.
2. In `.env` set `S3_PUBLIC_ENDPOINT=https://storage.yourdomain.com` and
   `S3_BIND=127.0.0.1`.
3. Uncomment the `caddy` service in `docker-compose.yml`. Create `Caddyfile`:

   ```
   sync.yourdomain.com     { reverse_proxy sync:3929 }
   storage.yourdomain.com  { reverse_proxy s3:9000 }
   ```

4. `docker compose up -d`. Caddy provisions TLS via Let's Encrypt.
5. In Deiden Browser point Server URL at `https://sync.yourdomain.com`.

## External S3 (Cloudflare R2 / Backblaze B2 / AWS)

Drop the `s3` service from `docker-compose.yml`, remove `depends_on`, and set
these env vars in `.env`:

```env
S3_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com   # or your provider
S3_REGION=auto                                               # R2 uses "auto"
S3_PUBLIC_ENDPOINT=https://<your-public-cdn>                 # bucket public URL
S3_ACCESS_KEY_ID=<from provider>
S3_SECRET_ACCESS_KEY=<from provider>
S3_FORCE_PATH_STYLE=true                                     # false only for AWS native
```

Cost estimate for puluhan akun (50 profiles):

- 50 profiles × ~20 MB each = 1 GB storage.
- Cloudflare R2: **$0.015/GB/mo + $0 egress** = ~$0.02/mo. Essentially free.
- Backblaze B2: ~$0.006/GB/mo.
- AWS S3: $0.023/GB/mo + egress charges.

R2 is the recommended choice for this scale.

## Troubleshooting

- **`/readyz` is green but sync fails with "Critical files failed to upload"**:
  `S3_PUBLIC_ENDPOINT` is wrong. The server tells your device where to
  upload via a presigned URL; if that URL points at `s3:9000` (compose-only),
  the device can't open it. Set it to a URL the device can reach.
- **401 from the sync server**: the `SYNC_TOKEN` in Deiden Browser does not
  match `.env`. They are compared byte-for-byte.
- **Storage container keeps restarting**: `--auth-key` in `docker-compose.yml`
  must match the two `S3_*` env vars. Double-check the formatting.
