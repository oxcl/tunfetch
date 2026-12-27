<div dir="rtl">

# tunfetch

[English](https://github.com/oxcl/tunfetch/blob/main/README.md) · [Deutsch](https://github.com/oxcl/tunfetch/blob/main/docs/README.de.md) · [Español](https://github.com/oxcl/tunfetch/blob/main/docs/README.es.md) · [Português](https://github.com/oxcl/tunfetch/blob/main/docs/README.pt.md) · [Русский](https://github.com/oxcl/tunfetch/blob/main/docs/README.ru.md) · [العربية](https://github.com/oxcl/tunfetch/blob/main/docs/README.ar.md) · [فارسی](https://github.com/oxcl/tunfetch/blob/main/docs/README.fa.md) · [简体中文](https://github.com/oxcl/tunfetch/blob/main/docs/README.zh.md) · [日本語](https://github.com/oxcl/tunfetch/blob/main/docs/README.ja.md) · [한국어](https://github.com/oxcl/tunfetch/blob/main/docs/README.ko.md)

> این متن ترجمه است. اگر تفاوتی دیدید، [README انگلیسی](../README.md) ملاک است.

⚡ جایگزین مستقیم <code dir="ltr">fetch()</code> برای [Cloudflare Workers](https://workers.cloudflare.com/) با پشتیبانی از پراکسی‌های SOCKS5، HTTP و HTTPS، ساخته‌شده با Rust و WASM 🦀

<code dir="ltr">fetch()</code> داخلی Workers نمی‌تواند از پراکسی استفاده کند. <code dir="ltr">tunfetch</code> همان آرگومان‌ها را می‌گیرد و یک <code dir="ltr">Response</code> استاندارد برمی‌گرداند. علاوه بر آن، گزینهٔ <code dir="ltr">proxy</code> و گزینه‌های <code dir="ltr">tls</code> را برای CAهای دلخواه می‌پذیرد.

**[وب‌سایت](https://oxcl.github.io/tunfetch/fa/)** · **[نمونه‌ها](https://github.com/oxcl/tunfetch/tree/main/examples)**

## 📦 نصب

<div dir="ltr">

```sh
npm install tunfetch-wasm
```

</div>

## 🚀 استفاده

<div dir="ltr">

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // هرچه به fetch() می‌دهید کار می‌کند: string/URL/Request، هدرها، هر نوع بدنه، حالت‌های ریدایرکت، AbortSignal و ...
    const res = await tunfetch("https://api.example.com/items", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ hello: "world" }),
      proxy: env.PROXY_URL, // e.g. "socks5://user:pass@proxy.example.com:1080"
    });

    return res;
  },
};
```

</div>

بدون <code dir="ltr">proxy</code> (و بدون <code dir="ltr">tls</code>)، <code dir="ltr">tunfetch</code> فقط <code dir="ltr">fetch()</code> بومی را صدا می‌زند، پس می‌توانید بی‌قیدوشرط همه‌جا از آن استفاده کنید.

مثل <code dir="ltr">fetch()</code>، مهلت زمانی داخلی ندارد. یک سیگنال بدهید، مثلاً <code dir="ltr">tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })</code>.

[نمونه‌های](https://github.com/oxcl/tunfetch/tree/main/examples) آمادهٔ اجرای بیشتر: یک گیت‌وی استریم، پراکسی جایگزین هنگام خطا، مراجع صدور گواهی دلخواه و اسکرپینگ با <code dir="ltr">HTMLRewriter</code>.

### 🔌 انواع پراکسی پشتیبانی‌شده

| طرح (scheme) | نمونه | پورت پیش‌فرض | توضیحات |
| --- | --- | --- | --- |
| <code dir="ltr">socks5</code> / <code dir="ltr">socks5h</code> | <code dir="ltr">socks5://user:pass@host:1080</code> | 1080 | نام کاربری و رمز عبور یا بدون احراز هویت؛ نام میزبان را همیشه خود پراکسی resolve می‌کند (پس هر دو طرح یکسان رفتار می‌کنند) |
| <code dir="ltr">http</code> | <code dir="ltr">http://user:pass@host:8080</code> | 80 | تونل <code dir="ltr">CONNECT</code> برای مقصدهای <code dir="ltr">https://</code> و درخواست با نشانی کامل برای مقصدهای <code dir="ltr">http://</code> |
| <code dir="ltr">https</code> | <code dir="ltr">https://user:pass@host:443</code> | 443 | مثل <code dir="ltr">http</code>، اما اتصال به پراکسی با TLS رمزگذاری می‌شود |

بزرگی و کوچکی حروف در طرح مهم نیست. نام کاربری و رمز عبور را percent-encode کنید (مثلاً با <code dir="ltr">encodeURIComponent</code>). مقصدهای <code dir="ltr">http://</code> و <code dir="ltr">https://</code> با همهٔ انواع پراکسی کار می‌کنند. اطلاعات ورود پراکسی هرگز در پیام‌های خطا دیده نمی‌شود.

### ⚙️ گزینه‌ها

<code dir="ltr">tunfetch(input, init)</code> همهٔ فیلدهای استاندارد <code dir="ltr">RequestInit</code> را می‌پذیرد، به‌علاوهٔ:

| گزینه | نوع | توضیح |
| --- | --- | --- |
| <code dir="ltr">proxy</code> | <code dir="ltr">string</code> | نشانی پراکسی (بخش بالا را ببینید). |
| <code dir="ltr">tls</code> | <code dir="ltr">{ ca?: string \| string[], rejectUnauthorized?: boolean }</code> | تنظیمات TLS برای مقصدهای <code dir="ltr">https://</code>: گواهی‌های CA مورد اعتماد بیشتر (با فرمت PEM، علاوه بر گواهی‌های ریشهٔ Mozilla که از پیش هستند) یا غیرفعال کردن بررسی گواهی. اگر <code dir="ltr">tls</code> را بدون <code dir="ltr">proxy</code> بدهید، اتصال مستقیم با TLS خود tunfetch برقرار می‌شود. <code dir="ltr">connect()</code> در Workers نمی‌تواند مستقیم به سایت‌های میزبانی‌شده روی Cloudflare وصل شود؛ برای آن‌ها از پراکسی (یا همان <code dir="ltr">fetch()</code> معمولی) استفاده کنید. |
| <code dir="ltr">proxyTls</code> | مثل <code dir="ltr">tls</code> | تنظیمات TLS برای اتصال به پراکسی <code dir="ltr">https://</code>. |

## 🧭 رفتار در مقایسه با <code dir="ltr">fetch()</code>

tunfetch طوری ساخته شده که مثل <code dir="ltr">fetch()</code> در Workers رفتار کند و رفتار این دو در workerd کنار هم مقایسه شده است.

**یکسان کار می‌کند**

* **ورودی‌ها:** رشته‌ها، <code dir="ltr">URL</code>، <code dir="ltr">Request</code> و همهٔ شکل‌های هدر.
* **بدنه‌ها:** رشته‌ها، <code dir="ltr">ArrayBuffer</code>، آرایه‌های نوع‌دار، <code dir="ltr">Blob</code>، <code dir="ltr">FormData</code>، <code dir="ltr">URLSearchParams</code> و استریم‌ها. استریم‌ها همزمان با خوانده شدن آپلود می‌شوند، پس لازم نیست آپلودهای بزرگ در حافظه جا شوند.
* **ریدایرکت‌ها:** <code dir="ltr">follow</code> و <code dir="ltr">manual</code>، قواعد متد و بدنه برای 301/302/303/307/308، حذف <code dir="ltr">Authorization</code> هنگام رفتن به origin دیگر، و <code dir="ltr">response.url</code> و <code dir="ltr">response.redirected</code>.
* **پاسخ‌ها:** بدنهٔ استریم، <code dir="ltr">HEAD</code>/204/304، چند <code dir="ltr">Set-Cookie</code>، و دیکد کردن <code dir="ltr">gzip</code> و <code dir="ltr">br</code> (<code dir="ltr">deflate</code> مثل Workers دست‌نخورده برگردانده می‌شود).
* **خطاها:** پشتیبانی از <code dir="ltr">AbortSignal</code> و <code dir="ltr">TypeError</code> برای خطاهای شبکه.

**تفاوت‌ها**

|  | tunfetch (با <code dir="ltr">proxy</code> یا <code dir="ltr">tls</code>) |
| --- | --- |
| نسخهٔ HTTP | فقط HTTP/1.1. |
| استفادهٔ دوباره از اتصال‌ها | فقط درون یک درخواست ورودی. Workers اجازه نمی‌دهد یک درخواست از اتصال‌های درخواست دیگر استفاده کند. |
| <code dir="ltr">redirect: "error"</code> | طبق مشخصات Fetch کار می‌کند. <code dir="ltr">fetch()</code> خود Workers در این حالت همهٔ درخواست‌ها را رد می‌کند. |
| بدنهٔ استریمی که وسط آپلود خطا می‌دهد | با <code dir="ltr">TypeError</code> شکست می‌خورد. Workers هرچه تا آن لحظه خوانده را مثل بدنهٔ کامل می‌فرستد. |
| بدنهٔ استریم هنگام ریدایرکت | 301/302/307/308 مثل Workers با <code dir="ltr">TypeError</code> شکست می‌خورند (استریم را نمی‌شود دو بار فرستاد). 303 به <code dir="ltr">GET</code> تبدیل می‌شود. |
| استریم‌هایی با طول مشخص (<code dir="ltr">FixedLengthStream</code> و <code dir="ltr">blob.stream()</code>) | به‌صورت chunked فرستاده می‌شوند، نه با <code dir="ltr">Content-Length</code>. |
| پراکسی تونل را رد می‌کند (مثلاً <code dir="ltr">407</code>) | با <code dir="ltr">TypeError</code> شکست می‌خورد. برای مقصدهای <code dir="ltr">http://</code> از راه پراکسی HTTP، پاسخ خود پراکسی برگردانده می‌شود. |
| گزینه‌های <code dir="ltr">cf</code> و کش Cloudflare | برای درخواست‌هایی که از پراکسی می‌گذرند اعمال نمی‌شوند. |
| نام میزبان غیر ASCII در <code dir="ltr">Location</code> ریدایرکت | رد می‌شود. |

**هزینهٔ CPU.** TLS به‌جای محیط اجرا در WebAssembly اجرا می‌شود، برای همین درخواست‌هایی که از پراکسی می‌گذرند بیشتر از <code dir="ltr">fetch()</code> بومی زمان CPU می‌گیرند. این عددها روی Cloudflare و با یک پراکسی واقعی اندازه‌گیری شده‌اند:

| درخواست از راه پراکسی | زمان CPU |
| --- | --- |
| <code dir="ltr">fetch()</code> بومی، برای مقایسه | ≈ 3 ms |
| HTTP ساده | ≈ 25 ms |
| HTTPS | 15–100 ms (اگر بشود نشست TLS ذخیره‌شده را از سر گرفت، تا ≈ 3 ms هم کم می‌شود) |
| دانلود ۵ مگابایت با HTTPS | 230–340 ms |

این مقدار راحت در پلن پولی Workers جا می‌شود، اما برای بیشتر درخواست‌های HTTPS از سقف ۱۰ میلی‌ثانیه‌ای پلن رایگان بیشتر است.

## ⚙️ چطور کار می‌کند

Workers می‌تواند اتصال خام TCP باز کند (<code dir="ltr">cloudflare:sockets</code>)، اما TLS خود محیط اجرا را نمی‌شود درون تونل پراکسی به کار برد. برای همین <code dir="ltr">tunfetch</code> یک کلاینت کامل را به WebAssembly کامپایل می‌کند: هندشیک SOCKS5 / HTTP <code dir="ltr">CONNECT</code>، TLS با [rustls](https://github.com/rustls/rustls) و گواهی‌های ریشهٔ Mozilla ([webpki-roots](https://github.com/rustls/webpki-roots))، و HTTP/1.1 با [hyper](https://hyper.rs/). یک لایهٔ نازک JavaScript آرگومان‌ها را با کلاس استاندارد <code dir="ltr">Request</code> یکدست می‌کند و یک <code dir="ltr">Response</code> استاندارد با بدنهٔ استریم می‌سازد.

## 📄 مجوز

[MIT](../LICENSE)

</div>
