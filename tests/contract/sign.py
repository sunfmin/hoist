"""sign.py <url>: curl config on stdin, as hoist writes it, its placeholders
swapped for the key in TENCENTCLOUD_SECRET_ID and TENCENTCLOUD_SECRET_KEY,
on stdout: `<id>`, `<timestamp>` and `<signature>` (TC3-HMAC-SHA256, as
Tencent Cloud's signature v3 page writes it), and `<user>`. A signature
that is no placeholder is kept, so a case can send a wrong one."""
import hashlib, hmac, os, re, sys, time

url, config = sys.argv[1], sys.stdin.read()
sid, key = os.environ["TENCENTCLOUD_SECRET_ID"], os.environ["TENCENTCLOUD_SECRET_KEY"]
config = config.replace("<user>", f"{sid}:{key}")
if "<signature>" in config:
    host = re.match(r"https://([^/]+)/", url).group(1)
    service = host.split(".")[0]
    action = re.search(r'header = "X-TC-Action: ([^"]+)"', config).group(1)
    payload = re.search(r'data-binary = "(.*)"\n', config).group(1)
    payload = payload.replace('\\"', '"').replace("\\\\", "\\")
    now = int(time.time())
    date = time.strftime("%Y-%m-%d", time.gmtime(now))
    canonical = (
        f"POST\n/\n\ncontent-type:application/json; charset=utf-8\nhost:{host}\n"
        f"x-tc-action:{action.lower()}\n\ncontent-type;host;x-tc-action\n"
        + hashlib.sha256(payload.encode()).hexdigest()
    )
    scope = f"{date}/{service}/tc3_request"
    to_sign = f"TC3-HMAC-SHA256\n{now}\n{scope}\n" + hashlib.sha256(canonical.encode()).hexdigest()
    k = ("TC3" + key).encode()
    for part in (date, service, "tc3_request"):
        k = hmac.new(k, part.encode(), hashlib.sha256).digest()
    signature = hmac.new(k, to_sign.encode(), hashlib.sha256).hexdigest()
    config = re.sub(r"Credential=<id>/[^,]*,", f"Credential={sid}/{scope},", config)
    config = config.replace("<timestamp>", str(now)).replace("<signature>", signature)
else:
    now = int(time.time())
    date = time.strftime("%Y-%m-%d", time.gmtime(now))
    config = re.sub(r"Credential=<id>/(\d{4}-\d\d-\d\d)", f"Credential={sid}/{date}", config)
    config = config.replace("<timestamp>", str(now))
sys.stdout.write(config)
