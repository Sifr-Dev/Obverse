<div dir="rtl" align="right">

[English](../VERIFICATION.md) | **العربية**

# التحقق

يوضّح هذا المستند ما يُختبَر، وكيف يُختبَر، وما يُسمح للنتيجة بادعائه.

## طبقات الاختبار

للمجموعة أربع طبقات.

### اختبارات الوحدة

تغطي خمسة وعشرون اختبارًا الأجزاء التي يمكن حسمها دون بناء حيّ:

| الوحدة | الاختبارات | الموضوع |
| --- | ---: | --- |
| `check` | 8 | التغطية، وقواعد الأدلة، والاستبعاد، وحالة البيئة، والقواعد المكسورة |
| `directives` | 5 | الصياغتان، والضجيج، والقيم الفارغة، وCRLF وNUL، وتجزئات المحتوى |
| `model` | 4 | إزالة التكرار، ودمج الوجود، وسقوف المسارات، وفصل الكتابات |
| `util` | 2 | التطبيع اللفظي والاحتواء |
| `verify` | 2 | مطابقة معرّف الحزمة والاختيار التلقائي للتحوير |
| `trace::bpf` | 2 | شكل المرشّح وعودة تتبّع واحدة لكل استدعاء نظام متتبَّع |
| `trace` | 2 | اشتقاق الدليل المؤقت واستبعاد أدوات القياس |

### اختبارات حيّة

يشغّل `tests/fixtures.rs` الملف التنفيذي `obverse` الحقيقي على عمليات
`cargo build --offline` حقيقية في 42 حالة: 39 حالة بحزمة واحدة و3 حالات بمساحة
عمل. وتحصل كل حالة على دليل target خاص بها، لأن الشجرة المعاد استخدامها تجعل
البناء الثاني بلا فعل، والبناء الذي لا يشغّل شيئًا لا يلاحظ شيئًا.

وتغطي الحالات:

* قراءة معلنة وقراءة غير معلنة؛
* فحص ملف غائب وفحص ملف موجود؛
* تعداد دليل بقاعدة مغطية وبدونها؛
* ملف برابط رمزي، ودليل برابط رمزي، وهدف readlink؛
* `openat` نسبي عبر واصف دليل؛
* عمليات ابنة وحفيدة؛
* عمليات بحث بيئية موجودة وغائبة وبـ `secure_getenv`؛
* سكربت بناء يخرج بقيمة غير صفرية قبل إصدار التوجيهات وبعدها؛
* عقد كامل وقاعدة excess؛
* قاعدة broken وتوجيه مشوَّه؛
* الصياغة القديمة بمحرف النقطتين المفرد؛
* `include_str!` يحلّه rustc ولا يحلّه سكربت البناء؛
* قراءة من `OUT_DIR`؛
* `chdir` تتبعه قراءة نسبية؛
* قراءات كثيرة، ومسار عميق، وقراءة كبيرة، ومسار Unicode؛
* المشي في الأدلة وإنشاء أبناء متكرر؛
* حزمة بلا سكربت بناء؛
* حزم متوازية بمجموعات إدخال منفصلة؛
* حزمتان تشتركان في إدخال واحد؛
* عضو مساحة عمل فاشل لا يسمّم شقيقه.

ويتحقق اختباران إضافيان للاختبارات من أن كل توجيه في الاختبارات ينجو من التحليل،
وأن مساحة العمل المتوازية لا تحمل إسنادًا عابرًا للحزم.

### نماذج الانحدار

يحاكي `tests/regressions.rs` شكلَي علة عامّين بحزم صناعية صغيرة مكتوبة من الصفر.
وهي ليست إعادة إنتاج للمشاريع الأصلية، ولا تدّعي شيئًا عن كودها الحالي.

**شكل Floresta #1519.** يعلن سكربت بناء `cargo::rerun-if-changed=../.git/HEAD`.
ويحلّ Cargo ذلك نسبةً إلى دليل الحزمة. وبعد انتقال الحزمة إلى `bin/florestad/`،
تسمّي القاعدة `bin/.git/HEAD` وهو غير موجود، بينما الملف المقصود أعلى بمستوى
واحد. ويعامل Cargo المسار المراقَب الغائب كمتغيّر، فيعيد السكربت التشغيل في كل
بناء. ويبلّغ `obverse check` عن القاعدة كـ `broken`.

**شكل miniextendr #1738.** يطبع سكربت بناء
`cargo::rerun-if-env-changed=MINIEXTENDR_LINT`، ويقرأ `src/broken.rs`، ويعود قبل
طباعة قاعدة ملف عندما يحوي المصدر علامة. فينجح السكربت وتفشل ترجمة الحزمة لأن
الملف المتوقع لم يُكتب قط. ويسجّل `obverse trace` القراءة، ولا تحمل المخرجات
المحفوظة إلا قاعدة البيئة، ويبلّغ `obverse check --build-failed` عن الملف كإدخال
`missing`.

ويقف الشكلان عند طرفي العقد. فأحدهما يعلن مسارًا لا يمكن تحقيقه أبدًا. والآخر
يقرأ ملفًا ولا يعلنه أبدًا.

### الحتمية والخصوصية

* يشغّل `tests/determinism.rs` البناء البارد نفسه مرتين ويتحقق من تطابق تجزئة
  التقرير وملاحظات الحزم ونمط التتبّع وتغطية البيئة والاكتمال. ويعيد أيضًا حساب
  التجزئة من الجسم المحفوظ ويُظهر أن تعديل ملاحظة يغيّرها.
* يشغّل `tests/privacy.rs` الحالة `fixtures/cases/env_secret` بقيمة سرّية معروفة
  ويتحقق من أن القيمة لا تظهر في التقرير ولا في الخطأ القياسي، وأن اسم المتغيّر
  ملاحظ، وأن ملاحظات البيئة لا تحمل حقل قيمة.

### مصفوفة التحوير

يقود `scripts/mutation-matrix.py` الأمر `obverse verify` على `fixtures/matrix`
التي تحوي 100 ملف معلن و100 ملف محايد. وكل تحوير معلن يجب أن يعيد تشغيل السكربت
ويغيّر مخرجاته. وكل تحوير محايد يجب ألا ينتج إعادة تشغيل ولا تغييرًا في المخرجات.
وأي شيء آخر مثال مضاد ويخرج السكربت بقيمة غير صفرية.

## تشغيل المجموعة

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --test-threads=1
python3 scripts/mutation-matrix.py
```

تتطلب الاختبارات الحيّة ptrace، و`cc` عاملًا للطبقة الوسيطة للبيئة، ودعم
`cargo build --offline` لحزم الاختبار. وتشغّل مهمة CI المستضافة على Ubuntu 24.04
الأوامر نفسها.

## مثال محلول

الادعاء ضيق بما يكفي لإظهاره من الطرف إلى الطرف. والمشروع أدناه حزمة Cargo حقيقية
بسكربت بناء واحد. ويقرأ سكربت البناء `data/input.txt` ويضمّن محتواه في الحزمة.

```bash
mkdir -p demo/src demo/data
cd demo

cat > Cargo.toml <<'EOF'
[package]
name = "demo"
version = "0.1.0"
edition = "2021"
build = "build.rs"
EOF

cat > src/lib.rs <<'EOF'
pub fn build_tag() -> &'static str {
    env!("DEMO_TAG")
}
EOF

printf 'release-2026\n' > data/input.txt

cat > build.rs <<'EOF'
fn main() {
    let input = std::fs::read_to_string("data/input.txt").unwrap_or_default();
    println!("cargo::rustc-env=DEMO_TAG={}", input.trim());
}
EOF
```

البناء الأول لا يعلن أي قاعدة للملف الذي يقرأه.

```bash
obverse trace --out report.json -- cargo build --offline
obverse check --report report.json --from-target-dir target
```

```text
   Compiling demo v0.1.0 (/tmp/opencode/obverse-demo-docs/demo)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.23s
obverse: traced `cargo build --offline` (mode seccomp, env full, 3400 events, 73 processes, 1 packages)
  demo                            23 inputs (9 probes),   0 env names, children: [-]
  report: report.json
  digest: ef650c40938f1c14f3507b1e0e0ca9553f7ed0f8c03bbe44d10f52b009c1685c
obverse check: 1 package(s), 1 missing, 0 excess, 0 broken, 0 unknown
  suppressed: 14 system paths, 0 toolchain/registry paths, 7 self-generated paths (not reported as missing rules)

  demo [needs_attention]  23 inputs, 0 covered, 0 rules
    error  missing  /tmp/opencode/obverse-demo-docs/demo/data/input.txt: file content was read; path was touched
           suggestion: cargo::rerun-if-changed=data/input.txt

  verdict: needs_attention (digest e2504624cc8048f4)
```

يخرج الفحص بالرمز 1 ويسمّي الملف غير المعلن. والمشروع نفسه يعلنه الآن.

```bash
cat > build.rs <<'EOF'
fn main() {
    println!("cargo::rerun-if-changed=data/input.txt");
    let input = std::fs::read_to_string("data/input.txt").unwrap_or_default();
    println!("cargo::rustc-env=DEMO_TAG={}", input.trim());
}
EOF

obverse trace --out report-declared.json -- cargo build --offline
obverse check --report report-declared.json --from-target-dir target
```

```text
   Compiling demo v0.1.0 (/tmp/opencode/obverse-demo-docs/demo)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.23s
obverse: traced `cargo build --offline` (mode seccomp, env full, 3358 events, 68 processes, 1 packages)
  demo                            23 inputs (9 probes),   0 env names, children: [-]
  report: report-declared.json
  digest: ef650c40938f1c14f3507b1e0e0ca9553f7ed0f8c03bbe44d10f52b009c1685c
obverse check: 1 package(s), 0 missing, 0 excess, 0 broken, 0 unknown
  suppressed: 14 system paths, 0 toolchain/registry paths, 7 self-generated paths (not reported as missing rules)

  demo [clean]  23 inputs, 2 covered, 1 rules

  verdict: clean (digest 8b0099cb9609c451)
```

الملاحظات متطابقة بين التشغيلين. أما العقد فليس كذلك: فالتشغيل الأول يترك القراءة
غير مغطاة، والثاني يغطيها. وذلك هو المنتج كله.

## ما لا تثبته المجموعة

* لا يثبت أن كل سكربت بناء ممكن يُلاحَظ بشكل صحيح. فمجموعة الاختبار عيّنة من
  السلوكيات، لا نموذج شامل لـ Linux.
* لا يثبت أن بناء حزمة قابل لإعادة الإنتاج أو مغلق أو آمن.
* لا يتحقق من المشاريع الأصلية المسمّاة في نماذج الانحدار.
* لا يثبت أن قاعدة `excess` خاطئة. فقد تكون القاعدة صحيحة لمنصة أو تهيئة ميزات
  لم يجرّبها التشغيل.
* لا يجعل سكربت بناء جديرًا بالثقة. فالسكربت قد يتجنب الملاحظة عمدًا. انظر
  [LIMITS.md](LIMITS.md).

## النتائج الحالية

شُغّلت الأوامر أعلاه على مضيف التطوير مع `obverse` مبنيًا بـ
`cargo build --release`.

يخرج `cargo fmt --all -- --check` بالرمز 0. ويخرج
`cargo clippy --locked --all-targets -- -D warnings` بالرمز 0. ويبلّغ
`cargo test --locked -- --test-threads=1` عن نجاح 32 وفشل 0:

| الهدف | النجاح |
| --- | ---: |
| اختبارات وحدة `src/lib.rs` | 25 |
| `tests/determinism.rs` | 1 |
| `tests/fixtures.rs` | 3 |
| `tests/privacy.rs` | 1 |
| `tests/regressions.rs` | 2 |

ويبلّغ `python3 scripts/mutation-matrix.py` عن 200 تحوير في 12.3s: 100 مغيّر، و0
محايد للمخرجات، و100 متجاهل، و0 خطأ. وكانت بذرة الأساس حتمية
(`nondeterministic=False`).

</div>
