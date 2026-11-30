# Inkwild infrastructure: one primary region (Frankfurt for playtests) on
# managed services. Agents open plans as pull requests; production applies
# need a human's approval.
#
#   terraform init && terraform plan -var-file=env/playtest.tfvars

terraform {
  required_version = ">= 1.9"
  required_providers {
    aws        = { source = "hashicorp/aws", version = "~> 6.0" }
    cloudflare = { source = "cloudflare/cloudflare", version = "~> 5.0" }
    random     = { source = "hashicorp/random", version = "~> 3.6" }
  }
  backend "s3" {
    # Configured per environment: terraform init -backend-config=env/<env>.backend.hcl
  }
}

provider "aws" {
  region = var.region
  default_tags { tags = { project = "inkwild", env = var.env } }
}

provider "cloudflare" {}

data "aws_availability_zones" "this" {}

module "vpc" {
  source  = "terraform-aws-modules/vpc/aws"
  version = "~> 6.0"

  name            = "inkwild-${var.env}"
  cidr            = "10.40.0.0/16"
  azs             = slice(data.aws_availability_zones.this.names, 0, 3)
  private_subnets = ["10.40.0.0/19", "10.40.32.0/19", "10.40.64.0/19"]
  public_subnets  = ["10.40.96.0/22", "10.40.100.0/22", "10.40.104.0/22"]
  database_subnets = ["10.40.112.0/24", "10.40.113.0/24", "10.40.114.0/24"]
  enable_nat_gateway = true
  single_nat_gateway = var.env != "prod"
}

module "eks" {
  source  = "terraform-aws-modules/eks/aws"
  version = "~> 21.0"

  name               = "inkwild-${var.env}"
  kubernetes_version = "1.34"
  vpc_id             = module.vpc.vpc_id
  subnet_ids         = module.vpc.private_subnets
  endpoint_public_access = true

  eks_managed_node_groups = {
    services = {
      instance_types = ["m7g.large"]
      ami_type       = "AL2023_ARM_64_STANDARD"
      min_size       = 2
      max_size       = 6
      desired_size   = 2
    }
    # Room servers: compute-optimised, public subnets for direct WebSocket
    # and (later) WebTransport traffic via Agones dynamic ports.
    rooms = {
      instance_types = ["c7g.large"]
      ami_type       = "AL2023_ARM_64_STANDARD"
      subnet_ids     = module.vpc.public_subnets
      min_size       = 1
      max_size       = var.max_room_nodes
      desired_size   = 1
      labels         = { "inkwild/role" = "rooms" }
    }
  }
}

resource "random_password" "db" {
  length  = 40
  special = false
}

module "aurora" {
  source  = "terraform-aws-modules/rds-aurora/aws"
  version = "~> 9.0"

  name           = "inkwild-${var.env}"
  engine         = "aurora-postgresql"
  engine_version = "17.5"
  instance_class = var.db_instance_class
  instances      = { one = {}, two = {} }
  vpc_id               = module.vpc.vpc_id
  db_subnet_group_name = module.vpc.database_subnet_group_name
  master_username      = "inkwild"
  master_password      = random_password.db.result
  manage_master_user_password = false
  storage_encrypted    = true
  backup_retention_period = 14
  deletion_protection  = var.env == "prod"
  security_group_rules = {
    eks = { source_security_group_id = module.eks.node_security_group_id }
  }
}

resource "aws_elasticache_serverless_cache" "valkey" {
  name               = "inkwild-${var.env}"
  engine             = "valkey"
  subnet_ids         = module.vpc.private_subnets
  security_group_ids = [module.eks.node_security_group_id]
}

# Strokes, replays, clips and Page manifests: R2 has no egress fees for
# content players load all day.
resource "cloudflare_r2_bucket" "content" {
  account_id = var.cloudflare_account_id
  name       = "inkwild-${var.env}-content"
  location   = "EEUR"
}

resource "aws_secretsmanager_secret" "app" {
  name = "inkwild/${var.env}"
}

resource "aws_secretsmanager_secret_version" "app" {
  secret_id = aws_secretsmanager_secret.app.id
  secret_string = jsonencode({
    DATABASE_URL     = "postgres://inkwild:${random_password.db.result}@${module.aurora.cluster_endpoint}:5432/inkwild?sslmode=require"
    INK_TOKEN_SECRET = random_password.token.result
    # ANTHROPIC_API_KEY and INK_ADMIN_TOKEN are added by a human, never by Terraform.
  })
  lifecycle { ignore_changes = [secret_string] }
}

resource "random_password" "token" {
  length  = 64
  special = false
}
