# SAM build for the household API Lambda.
#
# BuildMethod is `makefile` rather than `esbuild` because SAM's esbuild builder
# copies package.json into a scratch directory and runs `npm install` there, and
# npm cannot resolve pnpm's `workspace:*` protocol used by @nixus/shared. Bundling
# here instead uses the real workspace resolution and installs nothing. This is
# the same reason apps/api-bedrock, apps/api-account and apps/api-billing build
# this way.
#
# The emitted package.json pins `"type": "commonjs"`. Without it, a `.js` CJS
# bundle is interpreted as ESM by any Node that resolves this package's own
# `"type": "module"` up the directory tree, and the handler then exports nothing.
#
# `--target=node22` matches the template's `nodejs22.x` runtime (household spine,
# Stack table). It is deliberately NOT node24 as in api-billing: a bundle targeted
# at a newer runtime than the one it is deployed to fails at load with a syntax
# error rather than at build time.
#
# Nothing is marked `--external`: the AWS SDK clients are bundled into the one
# artifact, so the Lambda has no runtime resolution step and no dependency on what
# the managed runtime happens to ship.

ENTRY_POINT := src/functions/api.ts
LIFECYCLE_ENTRY_POINT := src/functions/lifecycle.ts
ESBUILD := node_modules/.bin/esbuild

.PHONY: build-HouseholdFunction build-HouseholdLifecycleFunction

build-HouseholdFunction:
	$(ESBUILD) $(ENTRY_POINT) \
		--bundle \
		--platform=node \
		--target=node22 \
		--format=cjs \
		--main-fields=module,main \
		--log-level=warning \
		--outfile=$(ARTIFACTS_DIR)/api.js
	printf '{"type":"commonjs"}' > $(ARTIFACTS_DIR)/package.json
	node -e "const m=require('$(ARTIFACTS_DIR)/api.js'); if (typeof m.handler !== 'function') { throw new Error('bundled artifact exports no handler'); }"
	node -e "const m=require('$(ARTIFACTS_DIR)/api.js'); if (typeof m.dispatch !== 'function') { throw new Error('bundled artifact exports no dispatcher'); }"

# Story 37.5's lifecycle Lambda, built exactly like the API one and from the same
# workspace: same target, same CJS shim, same load-time assertion that the
# artifact really exports what the template's Handler names.
build-HouseholdLifecycleFunction:
	$(ESBUILD) $(LIFECYCLE_ENTRY_POINT) \
		--bundle \
		--platform=node \
		--target=node22 \
		--format=cjs \
		--main-fields=module,main \
		--log-level=warning \
		--outfile=$(ARTIFACTS_DIR)/lifecycle.js
	printf '{"type":"commonjs"}' > $(ARTIFACTS_DIR)/package.json
	node -e "const m=require('$(ARTIFACTS_DIR)/lifecycle.js'); if (typeof m.handler !== 'function') { throw new Error('bundled artifact exports no handler'); }"
	node -e "const m=require('$(ARTIFACTS_DIR)/lifecycle.js'); if (typeof m.dispatchLifecycle !== 'function') { throw new Error('bundled artifact exports no dispatcher'); }"
