variable "REGISTRY" {
  default = "ghcr.io/michaelsstuff/ff2k"
}

variable "PRIMARY_TAG" {
  default = "develop"
}

variable "EXTRA_TAG" {
  default = ""
}

variable "GIT_SHA" {
  default = ""
}

variable "SOURCE_URL" {
  default = "https://github.com/michaelsstuff/ff2k"
}

variable "BUILD_FEATURES" {
  default = ""
}

function "image_tags" {
  params = [name]
  result = compact([
    "${REGISTRY}/${name}:${PRIMARY_TAG}",
    EXTRA_TAG != "" ? "${REGISTRY}/${name}:${EXTRA_TAG}" : "",
  ])
}

group "default" {
  targets = ["backend", "worker", "admin-backend"]
}

target "_common" {
  context    = "."
  dockerfile = "Dockerfile"
  platforms  = ["linux/amd64"]
  args = {
    BUILD_FEATURES = BUILD_FEATURES
  }
  labels = {
    "org.opencontainers.image.source"   = SOURCE_URL
    "org.opencontainers.image.revision" = GIT_SHA
  }
  cache-from = ["type=gha,scope=ff2k-docker"]
}

target "backend" {
  inherits = ["_common"]
  target   = "backend"
  tags     = image_tags("backend")
  # Export full shared builder stage + backend layers once to avoid parallel GHA cache write contention
  cache-to = ["type=gha,mode=max,scope=ff2k-docker"]
}

target "worker" {
  inherits = ["_common"]
  target   = "worker"
  tags     = image_tags("worker")
}

target "admin-backend" {
  inherits = ["_common"]
  target   = "admin-backend"
  tags     = image_tags("admin-backend")
}
