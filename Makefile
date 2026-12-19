# Image URL for build/push targets (Harbor, same pattern as windrose/palworld operators)
IMG ?= harbor.dataknife.net/library/bolster-operator:latest

VERSION ?= 0.1.0

CARGO ?= cargo
# Match Harbor/GitLab: refuse a dirty lockfile. Override with CARGO_FLAGS= for
# a one-off generate-lockfile.
CARGO_FLAGS ?= --locked
CARGO_BUILD_JOBS ?= 2

.PHONY: all
all: build

.PHONY: help
help: ## Show this help
	@awk 'BEGIN {FS = ":.*?## "} /^[a-zA-Z_-]+:.*?## / {printf "  %-16s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

.PHONY: build
build: ## Build workspace
	$(CARGO) build --workspace $(CARGO_FLAGS)

.PHONY: release
release: ## Build release binaries
	$(CARGO) build --workspace --release $(CARGO_FLAGS)

.PHONY: test
test: ## Run tests
	$(CARGO) test --workspace $(CARGO_FLAGS)

.PHONY: fmt
fmt: ## Format Rust sources
	$(CARGO) fmt --all

.PHONY: fmt-check
fmt-check: ## Check formatting (CI)
	$(CARGO) fmt --all -- --check

.PHONY: lint
lint: ## Clippy with warnings denied
	$(CARGO) clippy --workspace --all-targets $(CARGO_FLAGS) -- -D warnings

.PHONY: vet
vet: fmt-check lint ## Static checks (fmt + clippy)

.PHONY: ci
ci: vet test ## Local quality gate (matches CI jobs)

.PHONY: run
run: ## Run operator locally (director HTTP)
	$(CARGO) run $(CARGO_FLAGS) -p bolster-operator

.PHONY: authentik-ensure
authentik-ensure: ## Ensure Authentik OIDC from env (token is AUTHENTIK_TOKEN, not argv)
	$(CARGO) run $(CARGO_FLAGS) -p bolster-operator -- authentik-ensure

.PHONY: clean
clean: ## Remove target/
	$(CARGO) clean

.PHONY: docker-build
docker-build: ## Build operator image (cargo-chef, rust:1.89, distroless)
	docker build --build-arg CARGO_BUILD_JOBS=$(CARGO_BUILD_JOBS) -t $(IMG) .

.PHONY: docker-push
docker-push: ## Push operator image
	docker push $(IMG)

# Placeholders until M1 CRD install / deploy exist
.PHONY: install
install: ## Apply CRDs (M1+)
	@echo "install: not implemented until M1 CRD generation" && exit 1

.PHONY: deploy
deploy: ## Deploy operator (M1+)
	@echo "deploy: not implemented until M1 manifests" && exit 1
