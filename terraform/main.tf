terraform {
  required_version = ">= 1.11"

  required_providers {
    cloudflare = {
      source  = "cloudflare/cloudflare"
      version = "~> 5.30"
    }
  }

  # R2 through its S3 API. The endpoint and credentials come from the
  # environment, see .github/workflows/terraform.yml.
  backend "s3" {
    bucket       = "os-tracker-tfstate"
    key          = "terraform.tfstate"
    region       = "auto"
    use_lockfile = true

    skip_credentials_validation = true
    skip_metadata_api_check     = true
    skip_region_validation      = true
    skip_requesting_account_id  = true
    skip_s3_checksum            = true
    use_path_style              = true
  }
}

variable "account_id" {
  description = "Cloudflare account that owns the worker and the zone."
  type        = string
}

data "cloudflare_zone" "main" {
  filter = {
    name = "justmael.me"
  }
}

# Attaching the hostname also creates its DNS record and certificate. The
# worker itself is deployed by wrangler, not by Terraform.
resource "cloudflare_workers_custom_domain" "api" {
  account_id = var.account_id
  zone_id    = data.cloudflare_zone.main.zone_id
  hostname   = "os-tracker.justmael.me"
  service    = "os-tracker"
}
