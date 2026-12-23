// The newest published Frog: { version, title, size, sha256 }. A release is ready some minutes after
// the push that deployed the website, so the pages ask here for what to offer. Runs on Vercel.
export async function GET() {
  const from = await fetch('https://github.com/SarthakKrishak/Frog/releases/latest/download/update.json').catch(() => null);
  if (!from?.ok) return new Response(null, { status: 502 });
  return Response.json(await from.json(), { headers: { 'cache-control': 'public, max-age=0, s-maxage=300, stale-while-revalidate=86400' } });
}
