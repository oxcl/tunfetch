<div dir="rtl">

# tunfetch

[English](https://github.com/oxcl/tunfetch/blob/main/README.md) · [Deutsch](https://github.com/oxcl/tunfetch/blob/main/docs/README.de.md) · [Español](https://github.com/oxcl/tunfetch/blob/main/docs/README.es.md) · [Português](https://github.com/oxcl/tunfetch/blob/main/docs/README.pt.md) · [Русский](https://github.com/oxcl/tunfetch/blob/main/docs/README.ru.md) · [العربية](https://github.com/oxcl/tunfetch/blob/main/docs/README.ar.md) · [فارسی](https://github.com/oxcl/tunfetch/blob/main/docs/README.fa.md) · [简体中文](https://github.com/oxcl/tunfetch/blob/main/docs/README.zh.md) · [日本語](https://github.com/oxcl/tunfetch/blob/main/docs/README.ja.md) · [한국어](https://github.com/oxcl/tunfetch/blob/main/docs/README.ko.md)

> هذه ترجمة. عند وجود أي اختلاف، يُعتمد [ملف README الإنجليزي](../README.md).

⚡ بديل مباشر لـ <code dir="ltr">fetch()</code> في [Cloudflare Workers](https://workers.cloudflare.com/) يدعم بروكسيات SOCKS5 وHTTP وHTTPS، مبني بلغة Rust وتقنية WASM 🦀

لا تستطيع <code dir="ltr">fetch()</code> المدمجة في Workers استخدام بروكسي. تأخذ <code dir="ltr">tunfetch</code> المعاملات نفسها وتعيد كائن <code dir="ltr">Response</code> قياسيًا، وتقبل أيضًا الخيار <code dir="ltr">proxy</code> وخيارات <code dir="ltr">tls</code> لاستخدام جهات إصدار شهادات خاصة بك.

**[الموقع](https://oxcl.github.io/tunfetch/ar/)** · **[الأمثلة](https://github.com/oxcl/tunfetch/tree/main/examples)**

## 📦 التثبيت

<div dir="ltr">

```sh
npm install tunfetch-wasm
```

</div>

## 🚀 الاستخدام

<div dir="ltr">

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // يعمل كل ما يمكن تمريره إلى fetch(): string/URL/Request والترويسات وأي نوع محتوى وأوضاع إعادة التوجيه وAbortSignal وغيرها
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

من دون <code dir="ltr">proxy</code> (ومن دون <code dir="ltr">tls</code>)، تستدعي <code dir="ltr">tunfetch</code> دالة <code dir="ltr">fetch()</code> الأصلية مباشرة، لذا يمكنك استخدامها في كل مكان دون شروط.

كما في <code dir="ltr">fetch()</code>، لا توجد مهلة زمنية مدمجة. مرّر إشارة، مثل <code dir="ltr">tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })</code>.

المزيد من [الأمثلة](https://github.com/oxcl/tunfetch/tree/main/examples) الجاهزة للتشغيل: بوابة تعمل بالتدفق، والانتقال إلى بروكسي بديل، وجهات إصدار شهادات مخصصة، واستخراج البيانات باستخدام <code dir="ltr">HTMLRewriter</code>.

### 🔌 مخططات البروكسي المدعومة

| المخطط | مثال | المنفذ الافتراضي | ملاحظات |
| --- | --- | --- | --- |
| <code dir="ltr">socks5</code> / <code dir="ltr">socks5h</code> | <code dir="ltr">socks5://user:pass@host:1080</code> | 1080 | اسم مستخدم وكلمة مرور أو دون مصادقة؛ والبروكسي هو من يحلّ أسماء المضيفين دائمًا (لذلك يعمل المخططان بالطريقة نفسها) |
| <code dir="ltr">http</code> | <code dir="ltr">http://user:pass@host:8080</code> | 80 | نفق <code dir="ltr">CONNECT</code> لأهداف <code dir="ltr">https://</code>، وطلبات بالصيغة المطلقة لأهداف <code dir="ltr">http://</code> |
| <code dir="ltr">https</code> | <code dir="ltr">https://user:pass@host:443</code> | 443 | مثل <code dir="ltr">http</code>، لكن الاتصال بالبروكسي مشفّر باستخدام TLS |

لا فرق بين الأحرف الكبيرة والصغيرة في المخططات. رمّز اسم المستخدم وكلمة المرور بترميز النسبة المئوية (مثلًا باستخدام <code dir="ltr">encodeURIComponent</code>). تعمل أهداف <code dir="ltr">http://</code> و<code dir="ltr">https://</code> مع كل أنواع البروكسي. ولا تظهر بيانات اعتماد البروكسي أبدًا في رسائل الخطأ.

### ⚙️ الخيارات

تقبل <code dir="ltr">tunfetch(input, init)</code> كل حقول <code dir="ltr">RequestInit</code> القياسية، بالإضافة إلى:

| الخيار | النوع | الوصف |
| --- | --- | --- |
| <code dir="ltr">proxy</code> | <code dir="ltr">string</code> | عنوان URL للبروكسي (انظر أعلاه). |
| <code dir="ltr">tls</code> | <code dir="ltr">{ ca?: string \| string[], rejectUnauthorized?: boolean }</code> | إعدادات TLS لأهداف <code dir="ltr">https://</code>: شهادات CA موثوقة إضافية (بصيغة PEM، تُضاف إلى شهادات Mozilla الجذرية المدمجة)، أو إيقاف التحقق. عند تمرير <code dir="ltr">tls</code> من دون <code dir="ltr">proxy</code> يُفتح اتصال مباشر عبر TLS الخاص بـ tunfetch. لا تستطيع <code dir="ltr">connect()</code> في Workers الوصول مباشرة إلى المواقع المستضافة على Cloudflare، فاستخدم بروكسي لها (أو <code dir="ltr">fetch()</code> العادية). |
| <code dir="ltr">proxyTls</code> | مثل <code dir="ltr">tls</code> | إعدادات TLS للاتصال ببروكسي <code dir="ltr">https://</code>. |

## 🧭 السلوك مقارنةً بـ <code dir="ltr">fetch()</code>

صُمّم tunfetch ليتصرف مثل <code dir="ltr">fetch()</code> في Workers، وقورن سلوكهما جنبًا إلى جنب في workerd.

**يعمل بالطريقة نفسها**

* **المدخلات:** النصوص و<code dir="ltr">URL</code> و<code dir="ltr">Request</code> وكل صيغ الترويسات.
* **المحتوى:** النصوص و<code dir="ltr">ArrayBuffer</code> والمصفوفات المحددة النوع و<code dir="ltr">Blob</code> و<code dir="ltr">FormData</code> و<code dir="ltr">URLSearchParams</code> والتدفقات. تُرفع التدفقات أثناء قراءتها، فلا يلزم أن تتسع الذاكرة لعمليات الرفع الكبيرة.
* **إعادة التوجيه:** <code dir="ltr">follow</code> و<code dir="ltr">manual</code>، وقواعد الطريقة والمحتوى في 301/302/303/307/308، وحذف <code dir="ltr">Authorization</code> عند الانتقال إلى أصل آخر، و<code dir="ltr">response.url</code> و<code dir="ltr">response.redirected</code>.
* **الاستجابات:** محتوى متدفق، و<code dir="ltr">HEAD</code>/204/304، وتكرار <code dir="ltr">Set-Cookie</code>، وفك ترميز <code dir="ltr">gzip</code> و<code dir="ltr">br</code> (أما <code dir="ltr">deflate</code> فيُمرَّر كما هو، مثل Workers).
* **الأخطاء:** دعم <code dir="ltr">AbortSignal</code>، و<code dir="ltr">TypeError</code> عند فشل الشبكة.

**الاختلافات**

|  | tunfetch (مع <code dir="ltr">proxy</code> أو <code dir="ltr">tls</code>) |
| --- | --- |
| إصدار HTTP | HTTP/1.1 فقط. |
| إعادة استخدام الاتصالات | داخل الطلب الوارد الواحد فقط. لا تسمح Workers لطلب باستخدام اتصالات طلب آخر. |
| <code dir="ltr">redirect: "error"</code> | يعمل كما تنص مواصفة Fetch. أما <code dir="ltr">fetch()</code> في Workers فترفض كل الطلبات في هذا الوضع. |
| محتوى متدفق يفشل أثناء الرفع | يفشل الطلب بخطأ <code dir="ltr">TypeError</code>. أما Workers فترسل ما قُرئ حتى ذلك الحين كأنه مكتمل. |
| محتوى متدفق عند إعادة التوجيه | تفشل 301/302/307/308 بخطأ <code dir="ltr">TypeError</code> كما في Workers (لا يمكن إرسال التدفق مرتين). وتتحول 303 إلى <code dir="ltr">GET</code>. |
| تدفقات معروفة الطول (<code dir="ltr">FixedLengthStream</code> و<code dir="ltr">blob.stream()</code>) | تُرسل على أجزاء (chunked)، وليس باستخدام <code dir="ltr">Content-Length</code>. |
| البروكسي يرفض فتح النفق (مثل <code dir="ltr">407</code>) | يفشل الطلب بخطأ <code dir="ltr">TypeError</code>. وعند الوصول إلى أهداف <code dir="ltr">http://</code> عبر بروكسي HTTP، تُعاد استجابة البروكسي نفسه. |
| خيارات <code dir="ltr">cf</code> وذاكرة Cloudflare المؤقتة | لا تنطبق على الطلبات المارة عبر بروكسي. |
| اسم مضيف بأحرف غير ASCII في <code dir="ltr">Location</code> عند إعادة التوجيه | يُرفض. |

**تكلفة المعالج.** يعمل TLS داخل WebAssembly بدلًا من بيئة التشغيل، لذا تستهلك الطلبات المارة عبر بروكسي وقت معالج أكثر من <code dir="ltr">fetch()</code> الأصلية. قيست هذه الأرقام على Cloudflare باستخدام بروكسي حقيقي:

| طلب عبر بروكسي | وقت المعالج |
| --- | --- |
| <code dir="ltr">fetch()</code> الأصلية، للمقارنة | ≈ 3 ms |
| HTTP عادي | ≈ 25 ms |
| HTTPS | 15–100 ms (وقد ينخفض إلى ≈ 3 ms عند استئناف جلسة TLS محفوظة) |
| تنزيل 5 ميغابايت عبر HTTPS | 230–340 ms |

هذا مناسب تمامًا لخطة Workers المدفوعة، لكنه يتجاوز حد الخطة المجانية البالغ 10 مللي ثانية في معظم طلبات HTTPS.

## ⚙️ كيف يعمل

تستطيع Workers فتح اتصالات TCP خام (<code dir="ltr">cloudflare:sockets</code>)، لكن لا يمكن استخدام TLS الخاص ببيئة التشغيل داخل نفق بروكسي. لذلك تُصرِّف <code dir="ltr">tunfetch</code> عميلًا كاملًا إلى WebAssembly: مصافحة SOCKS5 / HTTP <code dir="ltr">CONNECT</code>، وTLS عبر [rustls](https://github.com/rustls/rustls) مع شهادات Mozilla الجذرية ([webpki-roots](https://github.com/rustls/webpki-roots))، وHTTP/1.1 عبر [hyper](https://hyper.rs/). وتوحّد طبقة JavaScript رقيقة المعاملات باستخدام الصنف القياسي <code dir="ltr">Request</code>، ثم تبني كائن <code dir="ltr">Response</code> قياسيًا بمحتوى متدفق.

## 📄 الرخصة

[MIT](../LICENSE)

</div>
