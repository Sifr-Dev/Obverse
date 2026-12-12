<p align="center"><img src="assets/brand/product.svg" alt="Obverse" width="64" height="64"></p>

<div align="center">

# Obverse

<p>
  <img alt="Rust" src="https://img.shields.io/badge/RUST-2021-ce422b?style=flat-square">
  <img alt="لينكس فقط" src="https://img.shields.io/badge/PLATFORM-linux-fcc624?style=flat-square">
  <img alt="رخصة MIT" src="https://img.shields.io/badge/LICENSE-MIT-green?style=flat-square">
  <a href="https://github.com/Sifr-Dev/Obverse/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Sifr-Dev/Obverse/actions/workflows/ci.yml/badge.svg"></a>
</p>

**أداة تحقق من عقد التخزين المؤقت بين سكربت بناء Cargo وقرار Cargo بإعادة البناء.**

</div>

<p align="center">
  <strong>العربية</strong> · <a href="README.md">English</a>
</p>

<div dir="rtl" align="right">

تتحقق أداة Obverse من العقد الذي يحدد متى يعيد Cargo تشغيل سكربت البناء. فهي
ترصد ما قرأه السكربت فعلياً من ملفات ومتغيرات بيئة، ثم تقارنه بتوجيهات
`rerun-if-changed` و`rerun-if-env-changed` التي صرح بها السكربت، وتعرض الفرق
بين الاثنين.

تجيب الأداة عن سؤالين لكل حزمة في عملية البناء:

1. **نقص التصريح.** هل قرأ السكربت ملفاً أو متغير بيئة لا تغطيه توجيهاته؟
   في هذه الحالة يعيد Cargo استخدام نتيجة قديمة بعد تغير ذلك المدخل.
2. **زيادة التصريح.** هل صرح السكربت بقاعدة لا تقابلها قراءة فعلية، أو بمسار
   غير موجود؟ في هذه الحالة يعيد Cargo تشغيل السكربت من دون تغير مؤثر.

تستهدف الأداة من يملك سكربت البناء ويريد دليلاً بدلاً من قائمة مراجعة. فهي
تشغل الأمر الحقيقي، وتسجل ما استشاره سكربت البناء، وتنتج تقارير JSON مرتبة
ومحددة المحتوى يمكن مقارنتها بين تشغيلين.

ليست Obverse نظام تخزين مؤقت، ولا صندوقاً رملياً، ولا مولّد قوائم مواد، ولا
متصفحاً لنداءات النظام، ولا ادعاءً بشأن العزل أو قابلية إعادة البناء الحتمية.
إنها تشغل أمرك بهويتك وصلاحياتك وترصده.

## الحالة

لينكس على x86_64 مع glibc. يثبت المتتبع مرشح seccomp-BPF ويستخدم ptrace عبر
`PTRACE_EVENT_SECCOMP` للتوقف عند نداءات النظام المتعلقة بالملفات والمجلدات
وتنفيذ البرامج وتغيير دليل العمل فقط، مع تراجع إلى تتبع كامل لنداءات النظام
عندما لا يتوفر seccomp. أما طبقة البيئة فهي مكتبة `LD_PRELOAD` تسجل الأسماء
فقط.

لا توجد ادعاءات بشأن Windows أو macOS أو musl أو العزل أو قابلية إعادة البناء
الحتمية أو وحدات proc-macro. يظل سكربت البناء قادراً على فعل كل ما يفعله
سكربت بناء عادي.

## التثبيت

```bash
cargo build --release
./target/release/obverse doctor
```

يلزم مترجم C باسم `cc` وقت البناء لتجميع مكتبة `LD_PRELOAD`. من دونه تبقى
الأداة قابلة للبناء، لكن تغطية متغيرات البيئة تظهر `unavailable` بدلاً من
التخمين.

## البدء السريع

يشغل هذا المثال حزمة `read_one` المرفقة، وهي تصرح بالملف الذي تقرأه.

```bash
./target/release/obverse doctor

cd fixtures/cases/read_one
export CARGO_TARGET_DIR=/tmp/obverse-quickstart-target
../../../target/release/obverse trace --out /tmp/obverse-quickstart.json -- cargo build --offline
../../../target/release/obverse check --report /tmp/obverse-quickstart.json --from-target-dir "$CARGO_TARGET_DIR"
```

```text
obverse doctor
  version: 0.1.0
  host: linux x86_64 (glibc, kernel 7.3.6-zen1-1-zen)
  yama ptrace_scope: 1 (0 or 1 required for the supervisor)
  seccomp actions: kill_process kill_thread trap errno user_notif trace log allow
  env shim: ~/.cache/obverse/shim/libobverse_envshim-ba4fb7c63ae60a90.so
  cgroup memory limit: unavailable
   Compiling read-one v0.1.0 ($HOME/repos/Obverse/fixtures/cases/read_one)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.22s
obverse: traced `cargo build --offline` (mode seccomp, env full, 3053 events, 61 processes, 1 packages)
  read-one                        23 inputs (9 probes),   0 env names, children: [-]
  report: /tmp/obverse-quickstart.json
  digest: 9452a84010c5e0a09a10f0c3c86016d8be7d549830b2a850b4d52687e5a121d6
obverse check: 1 package(s), 0 missing, 0 excess, 0 broken, 0 unknown
  suppressed: 14 system paths, 0 toolchain/registry paths, 7 self-generated paths (not reported as missing rules)

  read-one [clean]  23 inputs, 2 covered, 1 rules

  verdict: clean (digest d6d3ef314514dfee)
```

تقرير `trace` ملف JSON مرتب. ويسمي تقرير `check` كل مدخل مرصود وكل قاعدة
مصرح بها وكل نتيجة وبصمة. يوجد مثال كامل يبدأ بقراءة غير مصرح بها وينتهي بفحص
نظيف في [docs/VERIFICATION.md](docs/VERIFICATION.md).

## الأوامر

### `obverse trace`

```bash
obverse trace --out report.json -- cargo build --offline
```

يشغل الأمر تحت المراقبة ويكتب JSON مرتباً لا يحتوي على قيم متغيرات البيئة ولا
على محتويات الملفات. يحتوي التقرير، لكل حزمة Cargo يُسند إليها النشاط عبر
`CARGO_PKG_NAME` و`CARGO_MANIFEST_DIR`:

* ملاحظات المسارات بصيغة `(kind, path, presence, hits)`، حيث يكون النوع
  `read` أو `probe` أو `enumerate` أو `readlink` أو `write`؛
* ملاحظات متغيرات البيئة بصيغة `(name, presence, secure, hits)` من دون قيم؛
* أسماء الملفات التنفيذية للأبناء؛
* ما إذا كانت مكتبة البيئة قد حُقنت فعلاً في سكربتات البناء لتلك الحزمة.

حالة الخروج هي حالة خروج الأمر المتتبع، محصورة بين 0 و255، لذلك يفشل
`obverse trace -- cargo build` تماماً عندما يفشل `cargo build`. وتعذر كتابة
التقرير خطأ في الاستخدام بحالة خروج 2.

أبرز الخيارات: `--mode auto|seccomp|syscall` و`--no-shim`
و`--queue-capacity N` و`--strict-queue` و`--max-paths N` و`--quiet`.

### `obverse check`

```bash
obverse check --report report.json --from-target-dir target
obverse check --report report.json --output demo=target/debug/build/demo-<hash>/output
```

يطابق الملاحظات مع مخرجات سكربت البناء المحفوظة (`output` أو `run/stdout`).
تكون النتائج:

* `missing`: مدخل مرصود لا تغطيه قاعدة؛
* `excess`: قاعدة مصرح بها لا يقابلها مدخل مرصود؛
* `broken`: مسار مصرح به غير موجود، أو توجيه مشوّه؛
* `unknown`: قاعدة لا يمكن الحسم فيها لأن التغطية ناقصة.

تُستبعد مسارات النظام ومسارات سلسلة الأدوات وسجل الحزم وملفات `OUT_DIR` التي
أنشأها السكربت، وتُحصى ولا تُعرض كقواعد مفقودة.

يحلل `--build-failed` بناءً في مسار الخطأ. ويرفع `--strict` حالة "مصرح به ولم
يُلاحظ" إلى خطأ. ويقيد `--package NAME` التحليل بحزمة واحدة. ويكتب
`--json-out PATH` تقرير الفحص.

حالات الخروج: 0 نظيف، 1 يحتاج انتباهاً، 2 خطأ استخدام أو تقرير فارغ، 3 غير
حاسم.

### `obverse verify`

```bash
obverse verify --package fixtures/cases/read_one \
  --input data/input.txt --json-out verify.json
```

ينسخ الحزمة إلى مجلد مؤقت له `CARGO_TARGET_DIR` مستقل، ويبني بناءً بارداً ثم
دافئاً، ثم يغير مدخلاً واحداً في كل تجربة. يسجل ما إذا كان السكربت قد أعيد
تشغيله وما إذا تغيرت مخرجات البناء أو توجيهاته. يُلغى كل تغيير وتُعاد الحالة
الدافئة قبل التجربة التالية. لا يكتب في شجرة المصدر أو مجلد الهدف الأصلي، ولا
يعدل `build.rs` أبداً.

يمكن أن تكون المدخلات ملفات أو مجلدات. أنواع التغيير هي `auto` و`content`
و`touch` و`delete` و`create`. وتستخدم تجارب البيئة `--env NAME=VALUE` أو
`--env unset:NAME`. يجب أن تقبل الحزمة البناء عبر `cargo build --offline`.

حالات الخروج: 0 من دون أخطاء، 1 إذا فشلت تجربة واحدة على الأقل، 2 خطأ استخدام
أو فشل البناء الأساسي.

### `obverse doctor`

يطبع المضيف والنواة، وقيمة Yama `ptrace_scope`، وإجراءات seccomp المتاحة،
ومسار مكتبة البيئة، وحد ذاكرة cgroup. وهو الأمر الأول عند تعذر بدء التتبع.

## ما الذي ترصده الأداة

* **الإسناد بهوية العملية، لا بتخمين البيئة.** تُنسب العملية إلى حزمة فقط إذا
  كانت ملفاً تنفيذياً باسم `build-script-build` أو إذا كانت قد نُفذت بواسطة
  سكربت بناء. يحمل `rustc` أيضاً `CARGO_PKG_NAME`، لذلك فإن الإسناد عبر
  البيئة وحده يوزع قراءات rustc على الحزم خطأً.
* **تُحل واصفات المجلدات عبر `/proc/<pid>/fd/<n>`.** تُحل نداءات `openat`
  و`fstatat` النسبية مقابل واصف مجلد إلى الملف الذي تسميه، لا إلى دليل العمل.
* **المسارات المفقودة ملاحظات أيضاً.** تُسجل محاولة الفتح أو الفحص التي ترجع
  `ENOENT` بالقيمة `presence: absent`، لأن ظهور الملف لاحقاً قد يغير الناتج.
* **تعداد المجلد اعتماد على المجلد نفسه**، لا على كل عنصر فيه.
* **البيئة أسماء فقط.** ترصد المكتبة `getenv` و`secure_getenv`
  و`__secure_getenv` وتسجل الاسم والوجود وعلامة النسخة الآمنة. لا تدخل القيم
  السجل ولا التقرير ولا البصمة.
* **الذاكرة محدودة بالتصميم.** تعبر الأحداث قناة محدودة السعة. وعند امتلائها
  تُسقط الأحداث ويزيد العداد ويُعلَّم التقرير بـ `complete: false` مع سبب
  `dropped-events`. وكذلك تنتج حدود المسارات ومتغيرات البيئة لكل حزمة سبباً
  صريحاً بدلاً من نمو غير محدود.
* **النتيجة حتمية.** لا يحتوي التقرير على معرف عملية أو طابع زمني أو عنوان
  ذاكرة أو محتوى ملف. تُرتب المصفوفات حسب المحتوى، فينتج البناء نفسه البايتات
  والبصمة نفسها على المنصة نفسها.

## الحدود

Obverse أداة تطوير، وليست حداً أمنياً.

* لينكس x86_64 مع glibc فقط. جدول نداءات النظام وفحص معمارية seccomp خاصان
  بـ x86_64.
* سكربتات البناء الساكنة أو المرتبطة سكونياً، وlibc غير glibc، وإزالة
  `LD_PRELOAD`، والملفات ذات صلاحية setuid، كلها تجعل تغطية البيئة غير متاحة.
  تصبح القواعد عندها `unknown` لا `excess`.
* الملف المقروء عبر `io_uring` أو `sendfile` أو `splice` يُنسب إلى عملية الفتح،
  لا إلى عملية النقل.
* يستطيع سكربت البناء أن يتعمد تجاوز المراقبة بنداءات نظام خام أو كشف ptrace
  أو إغلاق سجل البيئة.
* تُعرض المسارات كما استخدمها سكربت البناء. لا تُوحد الروابط الصلبة ونقاط
  التركيب إلى inode واحد.
* يحتاج `verify` إلى حزمة قابلة للبناء دون اتصال. ينسخ المصدر لا `target`، ولا
  يجلب الاعتماديات.
* يسجل تقرير `trace` سطر الأمر، وقد يحتوي على وسائط حساسة.

الحد الكامل في [docs/LIMITS.md](docs/LIMITS.md).

## التوثيق

* [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): نموذج الرصد والإسناد والمطابقة
  وصيغة التقرير.
* [docs/VERIFICATION.md](docs/VERIFICATION.md): طبقات الاختبار ونماذج الأخطاء
  ومصفوفة التغييرات ومثال كامل من البداية إلى النهاية.
* [docs/LIMITS.md](docs/LIMITS.md): حدود المنصة والتغطية والدلالة.
* [docs/ar/](docs/ar/): النسخ العربية للمستندات الثلاثة، صفحة لكل صفحة
  إنجليزية.

<p align="center"><picture><source media="(prefers-color-scheme: light)" srcset="assets/brand/lockup-horizontal-light.svg"><img src="assets/brand/lockup-horizontal-dark.svg" alt="Sifr" width="240"></picture><br><sub><a href="https://sifr.is-a.dev/p/obverse/">Obverse</a> · part of <a href="https://sifr.is-a.dev">Sifr</a> · <a href="assets/brand/README.md">Brand assets</a></sub></p>

## الترخيص

MIT، راجع [LICENSE](LICENSE). حقوق النشر (c) 2026 Mohamed Salahy.

</div>
