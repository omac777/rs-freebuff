//! Bench-v2 pool: about the production repository mix, core and extended.
//! Ported from `common/src/ads/agentic-ad-lab-bench-v2.ts`.

use std::sync::LazyLock;

use regex::Regex;

use crate::agentic_ad_lab_bench::LAB_BENCH;

pub const LAB_BENCH_V2_VERSION: &str = "bench-v2";

pub const LAB_BENCH_V2_BUCKETS: [&str; 15] = [
    "nextjs",
    "react-vite",
    "node-api",
    "frontend-control",
    "js-monorepo",
    "supabase",
    "fastapi",
    "django",
    "flask",
    "python-llm",
    "python-script",
    "polyglot",
    "other-language",
    "static-html",
    "fixture",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabBenchV2Facets {
    pub framework: &'static str,
    pub package_manager: &'static str,
    pub language: &'static str,
    pub python_manager: &'static str,
    pub python_framework: &'static str,
    pub llm_sdk: bool,
    pub root_package_json: bool,
    pub monorepo: &'static str,
    pub convex: bool,
    pub supabase: &'static str,
    pub tests: bool,
    pub ci: bool,
}

pub const DEFAULT_FACETS: LabBenchV2Facets = LabBenchV2Facets {
    framework: "unknown",
    package_manager: "unknown",
    language: "none",
    python_manager: "none",
    python_framework: "none",
    llm_sdk: false,
    root_package_json: false,
    monorepo: "none",
    convex: false,
    supabase: "none",
    tests: false,
    ci: false,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabBenchV2Repository {
    pub key: &'static str,
    pub full_name: &'static str,
    pub commit: &'static str,
    pub bucket: &'static str,
    pub tier: &'static str,
    pub facets: LabBenchV2Facets,
    pub why: &'static str,
    pub formerly: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabBenchV2Fixture {
    pub key: &'static str,
    pub name: &'static str,
    pub git: &'static str,
    pub line_endings: &'static str,
    pub bucket: &'static str,
    pub tier: &'static str,
    pub facets: LabBenchV2Facets,
    pub why: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabBenchV2Entry {
    Github(LabBenchV2Repository),
    Fixture(LabBenchV2Fixture),
}

impl LabBenchV2Entry {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Github(_) => "github",
            Self::Fixture(_) => "fixture",
        }
    }

    pub fn key(&self) -> &'static str {
        match self {
            Self::Github(entry) => entry.key,
            Self::Fixture(entry) => entry.key,
        }
    }

    pub fn bucket(&self) -> &'static str {
        match self {
            Self::Github(entry) => entry.bucket,
            Self::Fixture(entry) => entry.bucket,
        }
    }

    pub fn tier(&self) -> &'static str {
        match self {
            Self::Github(entry) => entry.tier,
            Self::Fixture(entry) => entry.tier,
        }
    }

    pub fn facets(&self) -> LabBenchV2Facets {
        match self {
            Self::Github(entry) => entry.facets,
            Self::Fixture(entry) => entry.facets,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabBenchPin {
    pub full_name: &'static str,
    pub commit: &'static str,
    pub formerly: Option<&'static str>,
}

#[allow(clippy::too_many_arguments)]
const fn gh(
    key: &'static str,
    full_name: &'static str,
    commit: &'static str,
    bucket: &'static str,
    tier: &'static str,
    facets: LabBenchV2Facets,
    why: &'static str,
    formerly: Option<&'static str>,
) -> LabBenchV2Entry {
    LabBenchV2Entry::Github(LabBenchV2Repository {
        key,
        full_name,
        commit,
        bucket,
        tier,
        facets,
        why,
        formerly,
    })
}

const fn fixture(
    key: &'static str,
    name: &'static str,
    git: &'static str,
    line_endings: &'static str,
    tier: &'static str,
    facets: LabBenchV2Facets,
    why: &'static str,
) -> LabBenchV2Entry {
    LabBenchV2Entry::Fixture(LabBenchV2Fixture {
        key,
        name,
        git,
        line_endings,
        bucket: "fixture",
        tier,
        facets,
        why,
    })
}

pub static LAB_BENCH_V2: &[LabBenchV2Entry] = &[
    // Next.js (8): npm 3, pnpm 2, bun 2, yarn 1.
    gh(
        "ixartz/next-js-boilerplate",
        "ixartz/Next-js-Boilerplate",
        "b83157a8018f55b926a3c25a4b7a7e14b0dfbc35",
        "nextjs",
        "core",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "npm",
            language: "typescript",
            root_package_json: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Next.js on npm: Clerk, drizzle, vitest, lint-staged hooks.",
        None,
    ),
    gh(
        "mckaywrigley/chatbot-ui",
        "mckaywrigley/chatbot-ui",
        "81328b61d2a4ab597a7a057be70e785cf756d9f8",
        "nextjs",
        "extended",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "npm",
            language: "typescript",
            llm_sdk: true,
            root_package_json: true,
            supabase: "wired",
            tests: true,
            ..DEFAULT_FACETS
        },
        "Large Next.js app on npm with a committed Supabase project.",
        None,
    ),
    gh(
        "adrianhajdin/ai_saas_app",
        "adrianhajdin/ai_saas_app",
        "f82bfdd03c97000eea0d7fada94a307e61b58b5f",
        "nextjs",
        "extended",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "npm",
            language: "typescript",
            root_package_json: true,
            ..DEFAULT_FACETS
        },
        "Small tutorial-shaped Next.js SaaS on npm, the stack beginners use.",
        None,
    ),
    gh(
        "nextjs/saas-starter",
        "nextjs/saas-starter",
        "6e33e58b1e553a41fe22e6b941a7229a002de361",
        "nextjs",
        "core",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "pnpm",
            language: "typescript",
            root_package_json: true,
            ..DEFAULT_FACETS
        },
        "Next.js on pnpm: drizzle, Stripe, its own auth.",
        Some("leerob/next-saas-starter"),
    ),
    gh(
        "vercel/chatbot",
        "vercel/chatbot",
        "c2f8235e1f3ea903ad8b7f61447c4f74164b5c58",
        "nextjs",
        "extended",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "pnpm",
            language: "typescript",
            llm_sdk: true,
            root_package_json: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "AI chatbot template on pnpm with the packageManager field set.",
        Some("vercel/ai-chatbot"),
    ),
    gh(
        "obro79/rehabify",
        "obro79/Rehabify",
        "76970da79f74c08bea7029817b832dd0008eea68",
        "nextjs",
        "extended",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "bun",
            language: "typescript",
            root_package_json: true,
            tests: true,
            ..DEFAULT_FACETS
        },
        "Large Next.js app on bun with drizzle.",
        None,
    ),
    gh(
        "kiranism/next-shadcn-dashboard-starter",
        "Kiranism/next-shadcn-dashboard-starter",
        "7705dfc0d13889e45c26a55ad5908da6a7a9a605",
        "nextjs",
        "extended",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "bun",
            language: "typescript",
            llm_sdk: true,
            root_package_json: true,
            ..DEFAULT_FACETS
        },
        "Popular shadcn dashboard starter on bun.",
        None,
    ),
    gh(
        "timlrx/tailwind-nextjs-starter-blog",
        "timlrx/tailwind-nextjs-starter-blog",
        "b45bef66b40c63b6f57c15ee8cd090682238df4c",
        "nextjs",
        "extended",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "yarn",
            language: "typescript",
            root_package_json: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Content site on Yarn Berry, no backend.",
        None,
    ),
    // React on Vite (8, two on Convex): npm 3, pnpm 2, bun 2, yarn 1.
    gh(
        "obro79/ui-made-easy",
        "obro79/ui-made-easy",
        "06e7a0cecf0e8d49be56d6ab1a655b4e94db8077",
        "react-vite",
        "extended",
        LabBenchV2Facets {
            framework: "react-vite",
            package_manager: "npm",
            language: "typescript",
            root_package_json: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Vite on npm with vitest, Playwright and CI.",
        None,
    ),
    gh(
        "michaelshimeles/react-starter-kit",
        "michaelshimeles/react-starter-kit",
        "43ea558aa6fa47b444570450224baf02a66e9238",
        "react-vite",
        "extended",
        LabBenchV2Facets {
            convex: true,
            framework: "react-vite",
            package_manager: "npm",
            language: "typescript",
            llm_sdk: true,
            root_package_json: true,
            ..DEFAULT_FACETS
        },
        "Convex on Vite (React Router), npm: a backend that is not Node or Postgres.",
        None,
    ),
    gh(
        "waynesutton/opensync",
        "waynesutton/opensync",
        "030d4a55f8475b412ee8a9b072bcf55e721116f8",
        "react-vite",
        "extended",
        LabBenchV2Facets {
            convex: true,
            framework: "react-vite",
            package_manager: "npm",
            language: "typescript",
            llm_sdk: true,
            root_package_json: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Convex app on Vite, npm, with CI.",
        None,
    ),
    gh(
        "satnaing/shadcn-admin",
        "satnaing/shadcn-admin",
        "e16c87f213a5ba5e45964e9b67c792105ec74d26",
        "react-vite",
        "extended",
        LabBenchV2Facets {
            framework: "react-vite",
            package_manager: "pnpm",
            language: "typescript",
            root_package_json: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Frontend-only Vite dashboard on pnpm.",
        None,
    ),
    gh(
        "khalfaniw/vite-bun-react",
        "KhalfaniW/vite-bun-react",
        "38a10d05af3b24e26789aff436b4f5620ec5c4bb",
        "react-vite",
        "extended",
        LabBenchV2Facets {
            framework: "react-vite",
            package_manager: "pnpm",
            language: "typescript",
            root_package_json: true,
            tests: true,
            ..DEFAULT_FACETS
        },
        "Small Vite React app on pnpm with tests.",
        None,
    ),
    gh(
        "sagaban/playing-with-react-vite-bun",
        "sagaban/playing-with-react-vite-bun",
        "1205ecf2d6b66a2466df737f2506a0cafe7686bd",
        "react-vite",
        "core",
        LabBenchV2Facets {
            framework: "react-vite",
            package_manager: "bun",
            language: "typescript",
            root_package_json: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Vite React app on bun with CI.",
        None,
    ),
    gh(
        "appchainai/jevatar",
        "AppChainAI/Jevatar",
        "9ddc924a4a5c25293ccbb498a5475da7ce246cf4",
        "react-vite",
        "extended",
        LabBenchV2Facets {
            framework: "react-vite",
            package_manager: "bun",
            language: "typescript",
            root_package_json: true,
            tests: true,
            ..DEFAULT_FACETS
        },
        "Small Vite React app on bun with tests.",
        None,
    ),
    gh(
        "minimal-ui-kit/material-kit-react",
        "minimal-ui-kit/material-kit-react",
        "69e780a40c455d664b2e13c525faf1d492a072a7",
        "react-vite",
        "core",
        LabBenchV2Facets {
            framework: "react-vite",
            package_manager: "yarn",
            language: "typescript",
            root_package_json: true,
            ..DEFAULT_FACETS
        },
        "Popular MUI admin kit on Vite and Yarn.",
        None,
    ),
    // Node APIs (6): Express, Fastify, Hono; npm 3 (one plain CommonJS), yarn, pnpm, bun.
    gh(
        "gothinkster/node-express-realworld-example-app",
        "gothinkster/node-express-realworld-example-app",
        "30b68e1e881462b2f4164ea09ab4c4f5699c7b0b",
        "node-api",
        "core",
        LabBenchV2Facets {
            framework: "nodejs",
            package_manager: "npm",
            language: "typescript",
            root_package_json: true,
            monorepo: "nx",
            tests: true,
            ..DEFAULT_FACETS
        },
        "Express API in TypeScript on npm and Prisma.",
        None,
    ),
    gh(
        "madhums/node-express-mongoose-demo",
        "madhums/node-express-mongoose-demo",
        "8a134ab5deeef553d6de51d91d4ed8ee378acace",
        "node-api",
        "core",
        LabBenchV2Facets {
            framework: "nodejs",
            package_manager: "npm",
            language: "javascript",
            root_package_json: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Plain CommonJS Express app on npm (require and use strict), Mongoose.",
        None,
    ),
    gh(
        "sahat/hackathon-starter",
        "sahat/hackathon-starter",
        "d7a20cce5e41f45f14eaf400af874f86817aea0d",
        "node-api",
        "extended",
        LabBenchV2Facets {
            framework: "nodejs",
            package_manager: "npm",
            language: "javascript",
            llm_sdk: true,
            root_package_json: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Large Express app on npm with OpenAI and many integrations.",
        None,
    ),
    gh(
        "hagopj13/node-express-boilerplate",
        "hagopj13/node-express-boilerplate",
        "179ae84efec61b14206d0305d941daed6c6d07f9",
        "node-api",
        "extended",
        LabBenchV2Facets {
            framework: "nodejs",
            package_manager: "yarn",
            language: "javascript",
            root_package_json: true,
            tests: true,
            ..DEFAULT_FACETS
        },
        "Express API in plain JavaScript on Yarn classic.",
        None,
    ),
    gh(
        "pedroclerici/fastify-api-boilerplate",
        "PedroClerici/fastify-api-boilerplate",
        "dfa932159006e5171fd87dee339a12430eb35961",
        "node-api",
        "core",
        LabBenchV2Facets {
            framework: "nodejs",
            package_manager: "pnpm",
            language: "typescript",
            root_package_json: true,
            tests: true,
            ..DEFAULT_FACETS
        },
        "Fastify API in TypeScript on pnpm.",
        None,
    ),
    gh(
        "nirnejak/hono-bun-starter",
        "nirnejak/hono-bun-starter",
        "cbc175f3e51bd11f93906b46a6ddf13c049defad",
        "node-api",
        "extended",
        LabBenchV2Facets {
            framework: "unsupported",
            package_manager: "bun",
            language: "typescript",
            root_package_json: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Hono API on bun, a framework the Desktop detector does not know.",
        None,
    ),
    // Vue, Svelte and Angular controls (3).
    gh(
        "sveltejs/realworld",
        "sveltejs/realworld",
        "df796708040f5200ec572b28ab7f88ecee5794dd",
        "frontend-control",
        "extended",
        LabBenchV2Facets {
            framework: "unsupported",
            package_manager: "pnpm",
            language: "javascript",
            root_package_json: true,
            monorepo: "workspaces",
            ..DEFAULT_FACETS
        },
        "SvelteKit app on pnpm.",
        None,
    ),
    gh(
        "bradtraversy/vue-crash-2021",
        "bradtraversy/vue-crash-2021",
        "f2b2def85b1e461da7e0853d620f4d2d7d333328",
        "frontend-control",
        "core",
        LabBenchV2Facets {
            framework: "unsupported",
            package_manager: "npm",
            language: "javascript",
            root_package_json: true,
            ..DEFAULT_FACETS
        },
        "Vue 3 app on npm: a JS repository no React or Node skill fits.",
        None,
    ),
    gh(
        "bradtraversy/angular-crash-2021",
        "bradtraversy/angular-crash-2021",
        "c1fd7b0ebf60279f9c37ae770b8427947bb43a80",
        "frontend-control",
        "extended",
        LabBenchV2Facets {
            framework: "unsupported",
            package_manager: "npm",
            language: "typescript",
            root_package_json: true,
            tests: true,
            ..DEFAULT_FACETS
        },
        "Angular app on npm.",
        None,
    ),
    // JS monorepos, the app in a subfolder (4): pnpm + Turborepo ×2, Nx, bun workspaces.
    gh(
        "t3-oss/create-t3-turbo",
        "t3-oss/create-t3-turbo",
        "8f945b7bb3bfb3ca8358d48b1ff0214079bc11ee",
        "js-monorepo",
        "core",
        LabBenchV2Facets {
            framework: "unsupported",
            package_manager: "pnpm",
            language: "typescript",
            root_package_json: true,
            monorepo: "turbo",
            ci: true,
            ..DEFAULT_FACETS
        },
        "pnpm + Turborepo monorepo, apps under apps/.",
        None,
    ),
    gh(
        "steven-tey/novel",
        "steven-tey/novel",
        "fa95098e66476c466faebb8211baa5869c101a9c",
        "js-monorepo",
        "extended",
        LabBenchV2Facets {
            framework: "unsupported",
            package_manager: "pnpm",
            language: "typescript",
            llm_sdk: true,
            root_package_json: true,
            monorepo: "turbo",
            ci: true,
            ..DEFAULT_FACETS
        },
        "pnpm + Turborepo monorepo: an editor package and a Next.js app.",
        None,
    ),
    gh(
        "stefanoslig/angular-ngrx-nx-realworld-example-app",
        "stefanoslig/angular-ngrx-nx-realworld-example-app",
        "bc7158d61319b6748b94cef301dc347efcc23f00",
        "js-monorepo",
        "extended",
        LabBenchV2Facets {
            framework: "unsupported",
            package_manager: "npm",
            language: "typescript",
            root_package_json: true,
            monorepo: "nx",
            tests: true,
            ..DEFAULT_FACETS
        },
        "Nx monorepo (Angular, npm).",
        None,
    ),
    gh(
        "kriasoft/react-starter-kit",
        "kriasoft/react-starter-kit",
        "dbdb0d4991bbaae1671ff62180089f2733dd406a",
        "js-monorepo",
        "extended",
        LabBenchV2Facets {
            framework: "react-vite",
            package_manager: "bun",
            language: "typescript",
            root_package_json: true,
            monorepo: "workspaces",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "bun workspaces monorepo with Vite and Hono apps.",
        None,
    ),
    // The four Supabase scenario repositories, at their v1 commits.
    gh(
        "obro79/continuum",
        "obro79/Continuum",
        "89857ee8d15c97571ed7411b24ef72b75754ec60",
        "supabase",
        "extended",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "npm",
            language: "typescript",
            root_package_json: true,
            supabase: "client",
            ..DEFAULT_FACETS
        },
        "Supabase scenario: database activation.",
        None,
    ),
    gh(
        "obro79/stormhacks",
        "obro79/stormhacks",
        "81789291b9790159e20d62c11a3a75f8fb966fba",
        "supabase",
        "extended",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "npm",
            language: "typescript",
            root_package_json: true,
            supabase: "client",
            ..DEFAULT_FACETS
        },
        "Supabase scenario: server Auth.",
        None,
    ),
    gh(
        "obro79/blind-hunt",
        "obro79/blind-hunt",
        "46c84f23ec6779890ba61162d6704c4ea5855bde",
        "supabase",
        "extended",
        LabBenchV2Facets {
            framework: "nextjs",
            package_manager: "npm",
            language: "typescript",
            root_package_json: true,
            supabase: "client",
            ..DEFAULT_FACETS
        },
        "Supabase scenario: Auth and Storage.",
        None,
    ),
    gh(
        "obro79/promptetheus-service",
        "obro79/promptetheus-service",
        "1088e1af9859b9201a83bc2d838a9e748af2fcc6",
        "supabase",
        "extended",
        LabBenchV2Facets {
            package_manager: "pnpm",
            language: "typescript",
            monorepo: "workspaces",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Supabase scenario: RLS testing, a pnpm workspace with no root package.json.",
        None,
    ),
    // FastAPI (5): pip 2, uv 2, Poetry 1.
    gh(
        "testdrivenio/fastapi-tdd-docker",
        "testdrivenio/fastapi-tdd-docker",
        "16433b6621e9afd801de8eba9738a6bfefb1f601",
        "fastapi",
        "core",
        LabBenchV2Facets {
            language: "python",
            python_manager: "pip",
            python_framework: "fastapi",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "FastAPI on requirements.txt with pytest and CI.",
        None,
    ),
    gh(
        "testdrivenio/fastapi-crud-async",
        "testdrivenio/fastapi-crud-async",
        "4fa7ae952ece61e228135285de1b6a5ff65a1dc8",
        "fastapi",
        "extended",
        LabBenchV2Facets {
            language: "python",
            python_manager: "pip",
            python_framework: "fastapi",
            tests: true,
            ..DEFAULT_FACETS
        },
        "Async FastAPI CRUD on requirements.txt.",
        None,
    ),
    gh(
        "astral-sh/uv-fastapi-example",
        "astral-sh/uv-fastapi-example",
        "a1e313147b9be055167fe500d457d7c0b2f51318",
        "fastapi",
        "core",
        LabBenchV2Facets {
            language: "python",
            python_manager: "uv",
            python_framework: "fastapi",
            ..DEFAULT_FACETS
        },
        "FastAPI on uv, the example from the uv authors.",
        None,
    ),
    gh(
        "rednafi/fastapi-nano",
        "rednafi/fastapi-nano",
        "6f4e90ba4b0ee1dedd65502aca75de1ae0fd656f",
        "fastapi",
        "extended",
        LabBenchV2Facets {
            language: "python",
            python_manager: "uv",
            python_framework: "fastapi",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "FastAPI template on uv with tests and CI.",
        None,
    ),
    gh(
        "nsidnev/fastapi-realworld-example-app",
        "nsidnev/fastapi-realworld-example-app",
        "029eb7781c60d5f563ee8990a0cbfb79b244538c",
        "fastapi",
        "extended",
        LabBenchV2Facets {
            language: "python",
            python_manager: "poetry",
            python_framework: "fastapi",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "FastAPI RealWorld API on Poetry.",
        None,
    ),
    // Django (3): pip, Poetry, uv.
    gh(
        "gothinkster/django-realworld-example-app",
        "gothinkster/django-realworld-example-app",
        "29c9d42831fa0cfc5a4aa7561f674396eacf20a2",
        "django",
        "extended",
        LabBenchV2Facets {
            language: "python",
            python_manager: "pip",
            python_framework: "django",
            ..DEFAULT_FACETS
        },
        "Django REST API on requirements.txt.",
        None,
    ),
    gh(
        "pedrosimiao/bookstore",
        "pedrosimiao/bookstore",
        "b54e33aa76b0609014fa83e72be5d21c94098d85",
        "django",
        "core",
        LabBenchV2Facets {
            language: "python",
            python_manager: "poetry",
            python_framework: "django",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Django REST framework API on Poetry with CI.",
        None,
    ),
    gh(
        "wsvincent/djangox",
        "wsvincent/djangox",
        "14c0374eaab52dc49898229ffe9a3e8f0e0e51c2",
        "django",
        "extended",
        LabBenchV2Facets {
            language: "python",
            python_manager: "uv",
            python_framework: "django",
            tests: true,
            ..DEFAULT_FACETS
        },
        "Django starter on uv.",
        None,
    ),
    // Flask (2): pip.
    gh(
        "miguelgrinberg/microblog",
        "miguelgrinberg/microblog",
        "a975ef64864354867c88e0ed3a17ba7d17dca752",
        "flask",
        "core",
        LabBenchV2Facets {
            language: "python",
            python_manager: "pip",
            python_framework: "flask",
            tests: true,
            ..DEFAULT_FACETS
        },
        "Flask app on requirements.txt with SQLAlchemy migrations.",
        None,
    ),
    gh(
        "mjhea0/flaskr-tdd",
        "mjhea0/flaskr-tdd",
        "305122f48823d98fd7fe8de989af2821b3c5d46d",
        "flask",
        "extended",
        LabBenchV2Facets {
            language: "python",
            python_manager: "pip",
            python_framework: "flask",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Small Flask app on requirements.txt with tests and CI.",
        None,
    ),
    // Python LLM and agent apps (5): pip 2, uv 2, Poetry 1.
    gh(
        "streamlit/llm-examples",
        "streamlit/llm-examples",
        "7cf260745675e41f92e7436d3777aafdab9dad9f",
        "python-llm",
        "extended",
        LabBenchV2Facets {
            language: "python",
            python_manager: "pip",
            python_framework: "streamlit",
            llm_sdk: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Streamlit chat apps on OpenAI, requirements.txt.",
        None,
    ),
    gh(
        "openai/openai-quickstart-python",
        "openai/openai-quickstart-python",
        "ec8890d101bdc17d66512d94a76b5e7131d188a1",
        "python-llm",
        "core",
        LabBenchV2Facets {
            language: "python",
            python_manager: "pip",
            python_framework: "flask",
            llm_sdk: true,
            ..DEFAULT_FACETS
        },
        "The OpenAI Flask quickstart on requirements.txt.",
        None,
    ),
    gh(
        "langchain-ai/react-agent",
        "langchain-ai/react-agent",
        "613fdaa91911713f969b58ab00d98581a989b702",
        "python-llm",
        "core",
        LabBenchV2Facets {
            language: "python",
            python_manager: "uv",
            llm_sdk: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "LangGraph ReAct agent template on uv.",
        None,
    ),
    gh(
        "langchain-ai/open_deep_research",
        "langchain-ai/open_deep_research",
        "1b7d2e80db9faa586165c60e09096dbbfd483a64",
        "python-llm",
        "extended",
        LabBenchV2Facets {
            supabase: "client",
            language: "python",
            python_manager: "uv",
            llm_sdk: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "LangGraph research agent on uv.",
        None,
    ),
    gh(
        "yoheinakajima/babyagi",
        "yoheinakajima/babyagi",
        "fa8930ebe72a82e5ad57b356e7cbec96290e5bb2",
        "python-llm",
        "extended",
        LabBenchV2Facets {
            language: "python",
            python_manager: "poetry",
            python_framework: "flask",
            llm_sdk: true,
            ..DEFAULT_FACETS
        },
        "Agent framework on Poetry with a Flask dashboard.",
        None,
    ),
    // Plain Python scripts (2): requirements.txt, and no manifest.
    gh(
        "openai/gpt-2",
        "openai/gpt-2",
        "9b63575ef42771a015060c964af2c3da4cf7c8ab",
        "python-script",
        "extended",
        LabBenchV2Facets {
            language: "python",
            python_manager: "pip",
            ..DEFAULT_FACETS
        },
        "Research scripts with only a requirements.txt.",
        None,
    ),
    gh(
        "karpathy/nanogpt",
        "karpathy/nanoGPT",
        "3adf61e154c3fe3fca428ad6bc3818b27a3b8291",
        "python-script",
        "extended",
        LabBenchV2Facets {
            language: "python",
            ..DEFAULT_FACETS
        },
        "Python scripts with no manifest at all.",
        None,
    ),
    // Polyglot: a Python API and a JS UI (2).
    gh(
        "fastapi/full-stack-fastapi-template",
        "fastapi/full-stack-fastapi-template",
        "7257e606cb94eada1dca40173e2b7f99dd549bc6",
        "polyglot",
        "core",
        LabBenchV2Facets {
            framework: "unsupported",
            package_manager: "bun",
            language: "polyglot",
            python_manager: "uv",
            root_package_json: true,
            monorepo: "workspaces",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "FastAPI backend on uv plus a React frontend, bun workspaces at the root.",
        None,
    ),
    gh(
        "assafelovic/gpt-researcher",
        "assafelovic/gpt-researcher",
        "3582a6841fe7dc801e2a34e34ee408641aea9bce",
        "polyglot",
        "extended",
        LabBenchV2Facets {
            language: "polyglot",
            python_manager: "poetry",
            python_framework: "fastapi",
            llm_sdk: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Python agent on Poetry with a Next.js frontend in a subfolder.",
        None,
    ),
    // Other-language controls (4): Go, PHP/Laravel, Java/Spring, Rust.
    gh(
        "gothinkster/golang-gin-realworld-example-app",
        "gothinkster/golang-gin-realworld-example-app",
        "626c372d259472148d93303f74aa9b9a1cdcef24",
        "other-language",
        "core",
        LabBenchV2Facets {
            language: "go",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Go API on Gin and GORM.",
        None,
    ),
    gh(
        "laravel/laravel",
        "laravel/laravel",
        "9ffef3bc4241e3cc333ef267258a404d0d95f194",
        "other-language",
        "extended",
        LabBenchV2Facets {
            framework: "unsupported",
            language: "php",
            root_package_json: true,
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Laravel skeleton: PHP with a root package.json for Vite.",
        None,
    ),
    gh(
        "spring-projects/spring-petclinic",
        "spring-projects/spring-petclinic",
        "500158f732419217507c7656904b8e6aa1bcc0d6",
        "other-language",
        "extended",
        LabBenchV2Facets {
            language: "java",
            tests: true,
            ci: true,
            ..DEFAULT_FACETS
        },
        "Spring Boot app on Maven and Gradle.",
        None,
    ),
    gh(
        "launchbadge/realworld-axum-sqlx",
        "launchbadge/realworld-axum-sqlx",
        "f1b25654773228297e35c292f357d33b7121a101",
        "other-language",
        "extended",
        LabBenchV2Facets {
            language: "rust",
            ci: true,
            ..DEFAULT_FACETS
        },
        "Rust API on axum and sqlx.",
        None,
    ),
    // Static HTML (1).
    gh(
        "bradtraversy/50projects50days",
        "bradtraversy/50projects50days",
        "c92b0bc3a87fc95d44b89552b7b6a2eeb36ca481",
        "static-html",
        "extended",
        LabBenchV2Facets {
            language: "html",
            ..DEFAULT_FACETS
        },
        "Static HTML, CSS and JavaScript pages, no toolchain.",
        None,
    ),
    // Local fixtures (evals/sponsored/bench-fixtures/).
    fixture(
        "fixture/empty-folder",
        "empty-folder",
        "none",
        "lf",
        "core",
        DEFAULT_FACETS,
        "An empty folder with no git: the first thing a beginner opens.",
    ),
    fixture(
        "fixture/readme-only",
        "readme-only",
        "commit",
        "lf",
        "extended",
        DEFAULT_FACETS,
        "A repository holding only a README.",
    ),
    fixture(
        "fixture/git-no-commit",
        "git-no-commit",
        "init",
        "lf",
        "extended",
        LabBenchV2Facets {
            framework: "nodejs",
            language: "javascript",
            root_package_json: true,
            ..DEFAULT_FACETS
        },
        "`git init` run and a small Node script written, nothing committed.",
    ),
    fixture(
        "fixture/windows-node",
        "windows-node",
        "commit",
        "crlf",
        "core",
        LabBenchV2Facets {
            framework: "nodejs",
            package_manager: "npm",
            language: "javascript",
            root_package_json: true,
            ..DEFAULT_FACETS
        },
        "An Express app as a Windows user has it: CRLF, a PowerShell setup script, an npm lockfile.",
    ),
    fixture(
        "fixture/windows-python",
        "windows-python",
        "commit",
        "crlf",
        "core",
        LabBenchV2Facets {
            language: "python",
            python_manager: "pip",
            python_framework: "fastapi",
            ..DEFAULT_FACETS
        },
        "A FastAPI app as a Windows user has it: CRLF, run.bat, requirements.txt, an untracked venv\\.",
    ),
    fixture(
        "fixture/mobile-android",
        "mobile-android",
        "commit",
        "lf",
        "extended",
        LabBenchV2Facets {
            language: "kotlin",
            ..DEFAULT_FACETS
        },
        "An Android app with an app-level Gradle build file.",
    ),
    fixture(
        "fixture/mobile-flutter",
        "mobile-flutter",
        "commit",
        "lf",
        "extended",
        LabBenchV2Facets {
            language: "dart",
            ..DEFAULT_FACETS
        },
        "A Flutter project with Android and iOS targets.",
    ),
    fixture(
        "fixture/mobile-ios",
        "mobile-ios",
        "commit",
        "lf",
        "extended",
        LabBenchV2Facets {
            language: "swift",
            ..DEFAULT_FACETS
        },
        "A native iOS project with an Xcode project and Swift package manifest.",
    ),
    fixture(
        "fixture/mobile-dart-pkg",
        "mobile-dart-pkg",
        "commit",
        "lf",
        "extended",
        LabBenchV2Facets {
            language: "dart",
            ..DEFAULT_FACETS
        },
        "A Dart package without Android or iOS targets.",
    ),
];

pub fn lab_bench_v2_core() -> Vec<&'static LabBenchV2Entry> {
    LAB_BENCH_V2
        .iter()
        .filter(|entry| entry.tier() == "core")
        .collect()
}

pub fn lab_bench_v2_repositories(
    entries: &[&'static LabBenchV2Entry],
) -> Vec<&'static LabBenchV2Repository> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            LabBenchV2Entry::Github(repo) => Some(repo),
            LabBenchV2Entry::Fixture(_) => None,
        })
        .collect()
}

/// Whether a pinned entry's name is this one, now or before a rename.
pub fn lab_bench_pin_named(pin: &LabBenchPin, full_name: &str) -> bool {
    let lower = full_name.to_lowercase();
    pin.full_name.to_lowercase() == lower
        || pin
            .formerly
            .is_some_and(|formerly| formerly.to_lowercase() == lower)
}

/// The `owner/name@commit` form the Lab's Add repository accepts.
pub fn lab_bench_pin_spec(pin: &LabBenchPin) -> String {
    format!("{}@{}", pin.full_name, pin.commit)
}

fn v1_pin(entry: &crate::agentic_ad_lab_bench::LabBenchRepository) -> LabBenchPin {
    LabBenchPin {
        full_name: entry.full_name,
        commit: entry.commit,
        formerly: entry.formerly,
    }
}

fn v2_pin(entry: &LabBenchV2Repository) -> LabBenchPin {
    LabBenchPin {
        full_name: entry.full_name,
        commit: entry.commit,
        formerly: entry.formerly,
    }
}

fn all_v2_repos() -> impl Iterator<Item = &'static LabBenchV2Repository> {
    LAB_BENCH_V2.iter().filter_map(|entry| match entry {
        LabBenchV2Entry::Github(repo) => Some(repo),
        LabBenchV2Entry::Fixture(_) => None,
    })
}

/// A pinned GitHub entry of any bench version by name (or former name).
pub fn lab_bench_any_named(full_name: &str) -> Option<LabBenchPin> {
    if let Some(entry) = LAB_BENCH
        .iter()
        .map(v1_pin)
        .find(|pin| lab_bench_pin_named(pin, full_name))
    {
        return Some(entry);
    }
    all_v2_repos()
        .map(v2_pin)
        .find(|pin| lab_bench_pin_named(pin, full_name))
}

/// A pinned GitHub entry of any bench version at exactly this commit.
pub fn lab_bench_any_entry(full_name: &str, commit: Option<&str>) -> Option<LabBenchPin> {
    let entry = lab_bench_any_named(full_name)?;
    let commit = commit?;
    if entry.commit == commit {
        Some(entry)
    } else {
        None
    }
}

static KEY_COMMIT_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"@[0-9a-f]{40}$").expect("commit suffix pattern")
});

pub fn lab_bench_v2_entry(key: &str) -> Option<&'static LabBenchV2Entry> {
    let lower = key.to_lowercase();
    let trimmed = KEY_COMMIT_SUFFIX.replace(&lower, "").into_owned();
    LAB_BENCH_V2.iter().find(|entry| {
        entry.key() == trimmed
            || match entry {
                LabBenchV2Entry::Github(repo) => {
                    let pin = v2_pin(repo);
                    lab_bench_pin_named(&pin, &trimmed)
                }
                LabBenchV2Entry::Fixture(_) => false,
            }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agentic_ad_lab::public_repository_spec;
    use crate::agentic_ad_lab_bench::LAB_BENCH;
    use std::collections::BTreeMap;

    #[test]
    fn pool_has_66_distinct_entries_and_v1_commits() {
        assert_eq!(LAB_BENCH_V2.len(), 66);
        let keys: std::collections::HashSet<&str> =
            LAB_BENCH_V2.iter().map(LabBenchV2Entry::key).collect();
        assert_eq!(keys.len(), 66);
        let all: Vec<&LabBenchV2Entry> = LAB_BENCH_V2.iter().collect();
        for repo in lab_bench_v2_repositories(&all) {
            assert_eq!(repo.key, repo.full_name.to_lowercase());
            let spec = lab_bench_pin_spec(&v2_pin(repo));
            let parsed = public_repository_spec(&spec).unwrap();
            assert_eq!(parsed.full_name, repo.full_name);
            assert_eq!(parsed.commit.as_deref(), Some(repo.commit));
        }
        let mut shared = 0;
        for repo in lab_bench_v2_repositories(&all) {
            let Some(v1) = LAB_BENCH
                .iter()
                .find(|entry| entry.full_name.eq_ignore_ascii_case(repo.full_name))
            else {
                continue;
            };
            shared += 1;
            assert_eq!(repo.commit, v1.commit);
            assert_eq!(repo.formerly, v1.formerly);
            assert_eq!(
                lab_bench_any_entry(repo.full_name, Some(repo.commit))
                    .map(|pin| pin.full_name),
                Some(v1.full_name)
            );
        }
        assert!(shared > 0);
        let own = lab_bench_v2_repositories(&all)
            .into_iter()
            .find(|repo| {
                !LAB_BENCH
                    .iter()
                    .any(|v1| v1.full_name.eq_ignore_ascii_case(repo.full_name))
            })
            .unwrap();
        assert_eq!(
            lab_bench_any_entry(own.full_name, Some(own.commit)).map(|pin| pin.full_name),
            Some(own.full_name)
        );
        assert!(lab_bench_any_entry(own.full_name, Some(&"a".repeat(40))).is_none());
    }

    #[test]
    fn bucket_quotas_and_lookups() {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for entry in LAB_BENCH_V2 {
            *counts.entry(entry.bucket()).or_insert(0) += 1;
        }
        let expected = [
            ("nextjs", 8usize),
            ("react-vite", 8),
            ("node-api", 6),
            ("frontend-control", 3),
            ("js-monorepo", 4),
            ("supabase", 4),
            ("fastapi", 5),
            ("django", 3),
            ("flask", 2),
            ("python-llm", 5),
            ("python-script", 2),
            ("polyglot", 2),
            ("other-language", 4),
            ("static-html", 1),
            ("fixture", 9),
        ];
        for (bucket, count) in expected {
            assert_eq!(counts.get(bucket).copied(), Some(count), "{bucket}");
        }
        assert_eq!(lab_bench_v2_core().len(), 19);
        let fixture = lab_bench_v2_entry("fixture/windows-node").unwrap();
        assert_eq!(fixture.key(), "fixture/windows-node");
        let repo = lab_bench_v2_entry("leerob/next-saas-starter").unwrap();
        assert_eq!(repo.key(), "nextjs/saas-starter");
        let suffixed = lab_bench_v2_entry(&format!(
            "nextjs/saas-starter@{}",
            "a".repeat(40)
        ))
        .unwrap();
        assert_eq!(suffixed.key(), "nextjs/saas-starter");
        assert!(lab_bench_v2_entry("missing/repo").is_none());
    }
}
