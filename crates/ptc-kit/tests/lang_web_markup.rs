//! Outline and symbol coverage for the HTML, XML, CSS, SCSS, Vue, Svelte, and Astro extractors.

use ptc_kit::lang::Language;
use ptc_kit::model::{NodeKind, OutlineItem, OutlineOptions};
use ptc_kit::outline_source;

fn outline(lang: Language, source: &str, opts: &OutlineOptions) -> Vec<OutlineItem> {
    outline_source(&format!("fixture.{}", lang.code()), lang, source, opts)
        .expect("outline")
        .items
}

fn outline_all(lang: Language, source: &str) -> Vec<OutlineItem> {
    outline(lang, source, &OutlineOptions::default())
}

fn qualified_names(items: &[OutlineItem]) -> Vec<&str> {
    items.iter().map(|item| item.qualified_name.as_str()).collect()
}

fn item<'a>(items: &'a [OutlineItem], qualified: &str) -> &'a OutlineItem {
    items
        .iter()
        .find(|item| item.qualified_name == qualified)
        .unwrap_or_else(|| panic!("missing {qualified} in {:?}", qualified_names(items)))
}

fn missing(items: &[OutlineItem], qualified: &str) -> bool {
    items.iter().all(|item| item.qualified_name != qualified)
}

fn line_of(source: &str, needle: &str) -> usize {
    source
        .lines()
        .position(|line| line.contains(needle))
        .map(|index| index + 1)
        .unwrap_or_else(|| panic!("missing line {needle}"))
}

fn span(item: &OutlineItem) -> (usize, usize) {
    (item.start, item.end)
}

fn children_of<'a>(items: &'a [OutlineItem], parent: &str) -> Vec<&'a str> {
    items
        .iter()
        .filter(|item| item.parent.as_deref() == Some(parent))
        .map(|item| item.qualified_name.as_str())
        .collect()
}

fn has_children(items: &[OutlineItem], parent: &str) -> bool {
    items.iter().any(|item| item.parent.as_deref() == Some(parent))
}

const HTML_SOURCE: &str = r#"<!DOCTYPE html>
<html lang="en">
  <head id="head">
    <meta charset="utf-8">
    <title>Demo</title>
    <style>.hero { color: red; }</style>
    <script type="module" src="app.js"></script>
  </head>
  <body class="page">
    <header id="site-header">
      <h1>Demo Page</h1>
    </header>
    <nav id="main-nav">
      <a href="/">Home</a>
      <span id="badge">new</span>
    </nav>
    <main id="content">
      <section id="pricing" class="grid featured">
        <h2 id="pricing-title">Pricing <em>plans</em></h2>
        <article id="basic">
          <h3>Basic</h3>
          <p>Cheap</p>
        </article>
        <article>
          <h3>No id</h3>
        </article>
        <p class="note">Plain paragraph</p>
      </section>
      <form id="signup">
        <input name="email">
        <button>Go</button>
      </form>
      <div id="widget">
        <span id="inner">x</span>
      </div>
    </main>
    <template id="row-tpl">
      <tr><td id="cell">x</td></tr>
    </template>
    <footer id="site-footer"><p>bye</p></footer>
  </body>
</html>"#;

#[test]
fn html_extracts_landmarks_headings_and_ids_with_nesting() {
    let file = outline_source("index.html", Language::Html, HTML_SOURCE, &OutlineOptions::default())
        .expect("html outline");
    assert_eq!(file.language, "html");
    assert_eq!(file.error_count, 0);
    let items = file.items;

    let roots: Vec<&str> = items.iter().filter(|item| item.depth == 0).map(|item| item.name.as_str()).collect();
    assert_eq!(roots, vec!["html"]);

    let html = item(&items, "html");
    assert_eq!(html.kind, NodeKind::Module);
    assert_eq!(html.signature, "<html>");
    assert_eq!(span(html), (line_of(HTML_SOURCE, "<html lang"), line_of(HTML_SOURCE, "</html>")));

    let head = item(&items, "html > head#head");
    assert_eq!(head.kind, NodeKind::Module);
    assert_eq!(head.signature, "<head#head>");
    assert_eq!(span(head), (line_of(HTML_SOURCE, "<head id"), line_of(HTML_SOURCE, "</head>")));

    let style = item(&items, "html > head#head > style");
    assert_eq!(style.kind, NodeKind::Module);
    assert_eq!(style.signature, "<style>");
    assert_eq!(span(style).0, line_of(HTML_SOURCE, "<style>"), "style span starts on its tag");

    let script = item(&items, "html > head#head > script");
    assert_eq!(script.signature, r#"<script type="module" src="app.js">"#);

    let body = item(&items, "html > body");
    assert_eq!(body.signature, "<body.page>");

    let heading = item(&items, "html > body > header#site-header > Demo Page");
    assert_eq!(heading.kind, NodeKind::Heading);
    assert_eq!(heading.signature, "<h1>Demo Page</h1>");
    assert_eq!(span(heading), (line_of(HTML_SOURCE, "Demo Page"), line_of(HTML_SOURCE, "Demo Page")));

    let nav = item(&items, "html > body > nav#main-nav");
    assert_eq!(nav.signature, "<nav#main-nav>");
    assert!(span(nav).1 - span(nav).0 >= 1, "nav spans its block");
    assert!(missing(&items, "html > body > nav#main-nav > a"), "plain links stay out of the outline");
    assert_eq!(span(item(&items, "html > body > nav#main-nav > span#badge")).0, line_of(HTML_SOURCE, "badge"));

    let section = item(&items, "html > body > main#content > section#pricing");
    assert_eq!(section.signature, "<section#pricing.grid.featured>");
    assert_eq!(span(section), (line_of(HTML_SOURCE, "<section id"), line_of(HTML_SOURCE, "</section>")));

    let pricing = item(&items, "html > body > main#content > section#pricing > Pricing plans");
    assert_eq!(pricing.kind, NodeKind::Heading);
    assert_eq!(pricing.signature, r#"<h2 id="pricing-title">Pricing plans</h2>"#);
    assert_eq!(span(pricing).0, line_of(HTML_SOURCE, "Pricing <em>"));

    let basic = item(&items, "html > body > main#content > section#pricing > article#basic");
    assert_eq!(basic.signature, "<article#basic>");
    assert_eq!(
        span(item(&items, "html > body > main#content > section#pricing > article#basic > Basic")),
        (line_of(HTML_SOURCE, "<h3>Basic"), line_of(HTML_SOURCE, "<h3>Basic"))
    );

    let plain_article = item(&items, "html > body > main#content > section#pricing > article");
    assert_eq!(plain_article.signature, "<article>");
    assert!(missing(&items, "html > body > main#content > section#pricing > p"), "unidentified paragraphs stay out");
    assert!(missing(&items, "html > body > main#content > section#pricing > p.note"));

    let template = item(&items, "html > body > template#row-tpl");
    assert_eq!(template.signature, "<template#row-tpl>");
    assert_eq!(span(template), (line_of(HTML_SOURCE, "<template id"), line_of(HTML_SOURCE, "</template>")));
    assert!(missing(&items, "html > body > template#row-tpl > tr"), "plain wrapper rows are promoted through");
    assert_eq!(
        span(item(&items, "html > body > template#row-tpl > td#cell")),
        (line_of(HTML_SOURCE, "<td id"), line_of(HTML_SOURCE, "<td id"))
    );

    let footer = item(&items, "html > body > footer#site-footer");
    assert_eq!(span(footer).0, line_of(HTML_SOURCE, "<footer id"));
    assert!(missing(&items, "html > body > footer#site-footer > p"));
    assert!(missing(&items, "html > body > main#content > form#signup > button"));
}

const HTML_WRAPPER_SOURCE: &str = r#"<div class="outer">
  <div class="inner">
    <section aria-label="features">
      <h2 id="features">Features</h2>
    </section>
  </div>
  <div id="panel">
    <span id="inside">x</span>
    <span class="decorative">y</span>
  </div>
</div>"#;

#[test]
fn html_promotes_marked_children_through_unidentified_wrappers() {
    let items = outline_all(Language::Html, HTML_WRAPPER_SOURCE);
    let roots: Vec<&str> = qualified_names(&items)
        .into_iter()
        .filter(|name| !name.contains(' '))
        .collect();
    assert_eq!(roots, vec!["section", "div#panel"]);

    let section = item(&items, "section");
    assert_eq!(section.signature, "<section>");
    assert_eq!(span(section), (3, 5));
    assert!(missing(&items, "div.outer"));

    let heading = item(&items, "section > Features");
    assert_eq!(heading.kind, NodeKind::Heading);
    assert_eq!(heading.signature, r#"<h2 id="features">Features</h2>"#);

    let panel = item(&items, "div#panel");
    assert_eq!(span(panel), (7, 10));
    assert!(missing(&items, "div#panel > span"), "class-only spans stay out");
    assert_eq!(span(item(&items, "div#panel > span#inside")), (8, 8));
}

#[test]
fn html_depth_filter_keeps_only_requested_levels() {
    let top = outline(
        Language::Html,
        HTML_SOURCE,
        &OutlineOptions {
            max_depth: Some(1),
            ..Default::default()
        },
    );
    let names: Vec<&str> = top.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, vec!["html", "head#head", "body"]);
}

const XML_SOURCE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- service config -->
<project id="root" name="demo">
  <dependencies>
    <dependency key="core" groupId="org.example">
      <version>1.0.0</version>
    </dependency>
    <dependency key="util" groupId="org.example" />
  </dependencies>
  <build key="release">
    <plugin name="compiler">
      <option key="debug">false</option>
    </plugin>
  </build>
  <server name="api">
    <hosts>a.example.com</hosts>
  </server>
</project>"#;

#[test]
fn xml_extracts_nested_elements_with_identity_keys() {
    let items = outline_all(Language::Xml, XML_SOURCE);
    assert_eq!(qualified_names(&items)[0], "project#root");

    let project = item(&items, "project#root");
    assert_eq!(project.kind, NodeKind::Key);
    assert_eq!(project.signature, r#"<project id="root" name="demo">"#);
    assert_eq!(span(project), (3, 18));

    let dependencies = item(&items, "project#root > dependencies");
    assert_eq!(dependencies.kind, NodeKind::Key);
    assert_eq!(dependencies.signature, "<dependencies>");
    assert_eq!(span(dependencies), (4, 9));

    let core = item(&items, "project#root > dependencies > dependency#core");
    assert_eq!(core.signature, r#"<dependency key="core" groupId="org.example">"#);
    assert_eq!(span(core), (5, 7));

    let version = item(&items, "project#root > dependencies > dependency#core > version");
    assert_eq!(version.kind, NodeKind::Key);
    assert_eq!(version.signature, "<version>1.0.0</version>");
    assert_eq!(span(version), (6, 6));

    let util = item(&items, "project#root > dependencies > dependency#util");
    assert_eq!(util.signature, r#"<dependency key="util" groupId="org.example" />"#);
    assert_eq!(span(util), (8, 8));

    let option = item(&items, "project#root > build#release > plugin#compiler > option#debug");
    assert_eq!(option.signature, r#"<option key="debug">false</option>"#);
    assert_eq!(span(option), (12, 12));

    let hosts = item(&items, "project#root > server#api > hosts");
    assert_eq!(hosts.signature, "<hosts>a.example.com</hosts>");
    assert_eq!(span(hosts), (16, 16));

    assert!(items.iter().all(|item| item.name != "comment"), "XML comments stay out");
    assert_eq!(items.len(), 10);
}

const CSS_SOURCE: &str = r#"@charset "utf-8";
@layer base;
@layer components {
  .btn { color: red; }
}
@media (min-width: 768px) {
  .card { display: grid; }
  @supports (display: grid) {
    .grid { display: grid; }
  }
}
@container sidebar (min-width: 400px) {
  .item { float: none; }
}
@property --accent {
  syntax: "<color>";
  inherits: false;
}
@font-face {
  font-family: "Inter";
}
@keyframes fade {
  from { opacity: 0; }
  to { opacity: 1; }
}
#app > .card:hover,
.button.secondary {
  margin: 0;
}
* { box-sizing: border-box; }"#;

#[test]
fn css_extracts_layer_media_supports_container_and_selectors() {
    let items = outline_all(Language::Css, CSS_SOURCE);
    let roots: Vec<&str> = items.iter().filter(|item| item.depth == 0).map(|item| item.name.as_str()).collect();
    assert_eq!(
        roots,
        vec![
            "base",
            "components",
            "@media (min-width: 768px)",
            "sidebar",
            "--accent",
            "@font-face",
            "fade",
            "#app > .card:hover, .button.secondary",
            "*",
        ]
    );

    let base = item(&items, "base");
    assert_eq!(base.kind, NodeKind::Module);
    assert_eq!(base.signature, "@layer base");
    assert_eq!(span(base), (2, 2));

    let components = item(&items, "components");
    assert_eq!(components.signature, "@layer components");
    assert_eq!(span(components), (3, 5));
    assert_eq!(span(item(&items, "components..btn")), (4, 4));

    let media = item(&items, "@media (min-width: 768px)");
    assert_eq!(media.kind, NodeKind::Module);
    assert_eq!(media.signature, "@media (min-width: 768px)");
    assert_eq!(span(media), (6, 11));

    let card = item(&items, "@media (min-width: 768px)..card");
    assert_eq!(card.kind, NodeKind::Class);
    assert_eq!(card.signature, ".card");
    assert_eq!(span(card), (7, 7));

    let supports = item(&items, "@media (min-width: 768px).@supports (display: grid)");
    assert_eq!(supports.signature, "@supports (display: grid)");
    assert_eq!(span(supports), (8, 10));
    assert_eq!(span(item(&items, "@media (min-width: 768px).@supports (display: grid)..grid")), (9, 9));

    let container = item(&items, "sidebar");
    assert_eq!(container.signature, "@container sidebar (min-width: 400px)");
    assert_eq!(span(container), (12, 14));
    assert_eq!(span(item(&items, "sidebar..item")), (13, 13));

    let property = item(&items, "--accent");
    assert_eq!(property.signature, "@property --accent");
    assert_eq!(span(property), (15, 18));

    assert_eq!(item(&items, "@font-face").signature, "@font-face");

    let fade = item(&items, "fade");
    assert_eq!(fade.signature, "@keyframes fade");
    assert_eq!(span(fade), (22, 25));
    assert!(!has_children(&items, "fade"), "keyframe steps are fields, not defaults");

    let grouped = item(&items, "#app > .card:hover, .button.secondary");
    assert_eq!(grouped.kind, NodeKind::Class);
    assert_eq!(grouped.signature, "#app > .card:hover, .button.secondary");
    assert_eq!(span(grouped), (26, 29));

    let universal = item(&items, "*");
    assert_eq!(universal.kind, NodeKind::Class);
    assert_eq!(span(universal), (30, 30));
}

const CSS_FIELDS_SOURCE: &str = r#":root {
  --gap: 8px;
  color: black;
}

@keyframes pulse {
  from { opacity: 0.2; }
  to { opacity: 1; }
}"#;

#[test]
fn css_include_fields_adds_declarations_and_keyframe_steps() {
    let plain = outline_all(Language::Css, CSS_FIELDS_SOURCE);
    assert_eq!(item(&plain, ":root").kind, NodeKind::Class);
    assert!(!has_children(&plain, ":root"));
    assert!(!has_children(&plain, "pulse"));

    let items = outline(
        Language::Css,
        CSS_FIELDS_SOURCE,
        &OutlineOptions {
            include_fields: true,
            ..Default::default()
        },
    );
    let gap = item(&items, ":root.--gap");
    assert_eq!(gap.kind, NodeKind::Field);
    assert_eq!(gap.signature, "--gap: 8px");
    assert_eq!(span(gap), (2, 2));
    assert_eq!(item(&items, ":root.color").signature, "color: black");

    let from = item(&items, "pulse.from");
    assert_eq!(from.kind, NodeKind::Field);
    assert_eq!(from.signature, "from");
    assert_eq!(span(from), (7, 7));
    assert_eq!(span(item(&items, "pulse.to")), (8, 8));
}

const SCSS_SOURCE: &str = r#"@use "sass:math";
$primary: #1a56db;
$radius: 4px;

@mixin flex-center($dir: row) {
  display: flex;
  flex-direction: $dir;
}

@function rem($px) {
  @return $px * 1rem;
}

@mixin card {
  border-radius: $radius;
  @content;
}

.card {
  $local: 2px;
  @include flex-center;
  padding: rem(8);
  &__title { font-weight: 700; }
  &:hover { color: $primary; }
  .nested { margin: 0; }
}

@media (max-width: 600px) {
  .card { display: none; }
}"#;

#[test]
fn scss_extracts_variables_mixins_functions_and_nested_rules() {
    let items = outline_all(Language::Scss, SCSS_SOURCE);
    let roots: Vec<&str> = items.iter().filter(|item| item.depth == 0).map(|item| item.name.as_str()).collect();
    assert_eq!(
        roots,
        vec!["$primary", "$radius", "flex-center", "rem", "card", ".card", "@media (max-width: 600px)"]
    );

    let primary = item(&items, "$primary");
    assert_eq!(primary.kind, NodeKind::Const);
    assert_eq!(primary.signature, "$primary: #1a56db");
    assert_eq!(span(primary), (2, 2));

    let flex = item(&items, "flex-center");
    assert_eq!(flex.kind, NodeKind::Fn);
    assert_eq!(flex.signature, "@mixin flex-center($dir: row)");
    assert_eq!(span(flex), (5, 8));
    assert!(!has_children(&items, "flex-center"), "declarations are gated by include_fields");

    let rem = item(&items, "rem");
    assert_eq!(rem.kind, NodeKind::Fn);
    assert_eq!(rem.signature, "@function rem($px)");
    assert_eq!(span(rem), (10, 12));

    let card = item(&items, "card");
    assert_eq!(card.kind, NodeKind::Fn);
    assert_eq!(card.signature, "@mixin card");
    assert_eq!(span(card), (14, 17));

    let rule = item(&items, ".card");
    assert_eq!(rule.kind, NodeKind::Class);
    assert_eq!(span(rule), (19, 26));
    let children = children_of(&items, ".card");
    assert_eq!(
        children,
        vec![".card.$local", ".card.&__title", ".card.&:hover", ".card..nested"]
    );
    assert_eq!(item(&items, ".card.$local").kind, NodeKind::Const);
    assert_eq!(span(item(&items, ".card.&:hover")), (24, 24));

    let media = item(&items, "@media (max-width: 600px)");
    assert_eq!(media.kind, NodeKind::Module);
    assert_eq!(span(media), (28, 30));
    assert_eq!(span(item(&items, "@media (max-width: 600px)..card")), (29, 29));
}

#[test]
fn scss_include_fields_nests_declarations_under_mixins_and_rules() {
    let items = outline(
        Language::Scss,
        SCSS_SOURCE,
        &OutlineOptions {
            include_fields: true,
            ..Default::default()
        },
    );
    let display = item(&items, "flex-center.display");
    assert_eq!(display.kind, NodeKind::Field);
    assert_eq!(display.signature, "display: flex");
    assert_eq!(span(display), (6, 6));
    assert_eq!(item(&items, "flex-center.flex-direction").signature, "flex-direction: $dir");
    assert_eq!(span(item(&items, "card.border-radius")), (15, 15));
    assert_eq!(item(&items, ".card.padding").signature, "padding: rem(8)");
    assert_eq!(span(item(&items, ".card.&__title.font-weight")), (23, 23));
}

const VUE_SOURCE: &str = r#"<script setup lang="ts">
import { ref } from "vue";
const count = ref(0);
interface Props { title: string }
function increment(): void { count.value++; }
</script>

<template>
  <div class="wrapper">
    <section id="hero" class="hero">
      <h1>{{ title }}</h1>
      <MyButton id="cta" @click="increment">Go</MyButton>
    </section>
    <span class="dot"></span>
  </div>
</template>

<style scoped lang="scss">
.hero { color: red; }
</style>"#;

#[test]
fn vue_extracts_sfc_sections_and_template_markup() {
    let items = outline_all(Language::Vue, VUE_SOURCE);
    let roots: Vec<&str> = items.iter().filter(|item| item.depth == 0).map(|item| item.name.as_str()).collect();
    assert_eq!(roots, vec!["script setup", "template", "style"]);

    let script = item(&items, "script setup");
    assert_eq!(script.kind, NodeKind::Module);
    assert_eq!(script.signature, r#"<script setup lang="ts">"#);
    assert_eq!(span(script), (1, 6));
    let script_children = children_of(&items, "script setup");
    assert_eq!(
        script_children,
        vec!["script setup.count", "script setup.Props", "script setup.increment"]
    );
    assert_eq!(item(&items, "script setup.count").kind, NodeKind::Const);
    assert_eq!(span(item(&items, "script setup.count")), (3, 3));
    assert_eq!(item(&items, "script setup.Props").kind, NodeKind::Interface);
    assert_eq!(item(&items, "script setup.increment").kind, NodeKind::Fn);

    let template = item(&items, "template");
    assert_eq!(template.signature, "<template>");
    assert_eq!(span(template), (8, 16));

    let hero = item(&items, "template.section#hero");
    assert_eq!(hero.kind, NodeKind::Module);
    assert_eq!(hero.signature, "<section#hero.hero>");
    assert_eq!(span(hero), (10, 13));
    assert!(missing(&items, "template.div.wrapper"), "unidentified wrappers are promoted through");
    assert!(missing(&items, "template.span"));

    let heading = item(&items, "template.section#hero.{{ title }}");
    assert_eq!(heading.kind, NodeKind::Heading);
    assert_eq!(heading.signature, "<h1>{{ title }}</h1>");
    assert_eq!(span(heading), (11, 11));

    let button = item(&items, "template.section#hero.MyButton#cta");
    assert_eq!(button.signature, "<MyButton#cta>");

    let style = item(&items, "style");
    assert_eq!(style.signature, r#"<style scoped lang="scss">"#);
    assert_eq!(span(style), (18, 20));
}

const SVELTE_SOURCE: &str = r#"<script context="module" lang="ts">
  export const prerender = true;
</script>

<script lang="ts">
  export let name: string = "world";
  let count = 0;
  function increment(): void { count += 1; }
</script>

<svelte:head>
  <title>Hello</title>
</svelte:head>

<svelte:window on:resize={() => {}} />

{#if count > 0}
  <section id="counter">
    <h2>Count</h2>
  </section>
{/if}

<main id="app">
  <h1>Hello {name}</h1>
  <button id="go" on:click={increment}>{count}</button>
</main>

<style>
  main { color: red; }
</style>"#;

#[test]
fn svelte_extracts_scripts_top_level_markup_and_if_blocks() {
    let items = outline_all(Language::Svelte, SVELTE_SOURCE);
    let roots: Vec<&str> = items.iter().filter(|item| item.depth == 0).map(|item| item.name.as_str()).collect();
    assert_eq!(roots, vec!["script module", "script", "section#counter", "main#app", "style"]);

    let module_script = item(&items, "script module");
    assert_eq!(module_script.signature, r#"<script context="module" lang="ts">"#);
    assert_eq!(span(module_script), (1, 3));
    assert_eq!(item(&items, "script module.prerender").kind, NodeKind::Const);
    assert_eq!(span(item(&items, "script module.prerender")), (2, 2));

    let script = item(&items, "script");
    assert_eq!(span(script), (5, 9));
    let children = children_of(&items, "script");
    assert_eq!(children, vec!["script.name", "script.count", "script.increment"]);
    assert_eq!(item(&items, "script.name").signature, r#"export let name: string = "world""#);
    assert_eq!(item(&items, "script.increment").kind, NodeKind::Fn);

    let counter = item(&items, "section#counter");
    assert_eq!(counter.signature, "<section#counter>");
    assert_eq!(span(counter), (18, 20));
    assert_eq!(item(&items, "section#counter.Count").kind, NodeKind::Heading);

    let main = item(&items, "main#app");
    assert_eq!(span(main), (23, 26));
    let heading = item(&items, "main#app.Hello {name}");
    assert_eq!(heading.kind, NodeKind::Heading);
    assert_eq!(heading.signature, "<h1>Hello {name}</h1>");
    assert_eq!(span(item(&items, "main#app.button#go")), (25, 25));

    assert!(missing(&items, "svelte:head"), "svelte special elements are not landmarks");
    assert!(missing(&items, "title"));
    assert_eq!(span(item(&items, "style")), (28, 30));
}

const ASTRO_SOURCE: &str = r#"---
import Layout from "../layouts/Layout.astro";

interface Props {
  title: string;
}

const { title } = Astro.props;

function helper(n: number): number {
  return n * 2;
}
---

<Layout title={title}>
  <section id="hero" class="hero">
    <h1>{title}</h1>
  </section>
  <Fragment slot="footer">
    <footer id="site-footer">bye</footer>
  </Fragment>
</Layout>

<style>
  h1 { color: red; }
</style>"#;

#[test]
fn astro_extracts_frontmatter_typescript_markup_and_style() {
    let items = outline_all(Language::Astro, ASTRO_SOURCE);
    let roots: Vec<&str> = items.iter().filter(|item| item.depth == 0).map(|item| item.name.as_str()).collect();
    assert_eq!(roots, vec!["frontmatter", "section#hero", "footer#site-footer", "style"]);

    let frontmatter = item(&items, "frontmatter");
    assert_eq!(frontmatter.kind, NodeKind::Frontmatter);
    assert_eq!(frontmatter.signature, "---");
    assert_eq!(span(frontmatter), (1, 13));
    let children = children_of(&items, "frontmatter");
    assert_eq!(children, vec!["frontmatter.Props", "frontmatter.helper"]);

    let props = item(&items, "frontmatter.Props");
    assert_eq!(props.kind, NodeKind::Interface);
    assert_eq!(span(props), (4, 6), "embedded TS line numbers are offset into the SFC");

    let helper = item(&items, "frontmatter.helper");
    assert_eq!(helper.kind, NodeKind::Fn);
    assert_eq!(span(helper), (10, 12));

    let hero = item(&items, "section#hero");
    assert_eq!(hero.signature, "<section#hero.hero>");
    assert_eq!(span(hero), (16, 18));
    assert!(missing(&items, "Layout"), "component wrappers are promoted through");

    let heading = item(&items, "section#hero.{title}");
    assert_eq!(heading.kind, NodeKind::Heading);
    assert_eq!(heading.signature, "<h1>{title}</h1>");

    let footer = item(&items, "footer#site-footer");
    assert_eq!(footer.signature, "<footer#site-footer>");
    assert_eq!(span(footer), (20, 20));

    assert_eq!(span(item(&items, "style")), (24, 26));
}

const SCSS_PLACEHOLDER_SOURCE: &str = r#"%visually-hidden {
  position: absolute;
}

%clearfix {
  &:after { content: ""; }
}"#;

#[test]
fn scss_extracts_placeholder_selectors_with_nested_rules() {
    let items = outline_all(Language::Scss, SCSS_PLACEHOLDER_SOURCE);
    assert_eq!(qualified_names(&items), vec!["%visually-hidden", "%clearfix", "%clearfix.&:after"]);

    let hidden = item(&items, "%visually-hidden");
    assert_eq!(hidden.kind, NodeKind::Class);
    assert_eq!(hidden.signature, "%visually-hidden");
    assert_eq!(span(hidden), (1, 3));

    let clearfix = item(&items, "%clearfix");
    assert_eq!(span(clearfix), (5, 7));
    assert_eq!(span(item(&items, "%clearfix.&:after")), (6, 6));
}

const HTML_INLINE_SCRIPT_SOURCE: &str = r#"<body>
  <script>
    const answer = 42;
    function boot() {}
  </script>
</body>"#;

#[test]
fn html_parses_inline_script_declarations_into_the_section() {
    let items = outline_all(Language::Html, HTML_INLINE_SCRIPT_SOURCE);
    assert_eq!(
        qualified_names(&items),
        vec!["body", "body > script", "body > script > answer", "body > script > boot"]
    );

    let script = item(&items, "body > script");
    assert_eq!(script.kind, NodeKind::Module);
    assert_eq!(span(script), (2, 5));

    let answer = item(&items, "body > script > answer");
    assert_eq!(answer.kind, NodeKind::Const);
    assert_eq!(answer.signature, "const answer = 42");
    assert_eq!(span(answer), (3, 3));
    assert_eq!(item(&items, "body > script > boot").kind, NodeKind::Fn);
}

#[test]
fn empty_sources_produce_no_items_for_every_web_language() {
    for language in [
        Language::Html,
        Language::Xml,
        Language::Css,
        Language::Scss,
        Language::Vue,
        Language::Svelte,
        Language::Astro,
    ] {
        let file = outline_source("empty", language, "", &OutlineOptions::default())
            .unwrap_or_else(|error| panic!("{language:?}: {error}"));
        assert!(file.items.is_empty(), "{language:?} emitted items for empty source");
    }
}
