variable "env" {
  description = "playtest | alpha | prod"
  type        = string
}

variable "region" {
  description = "Primary region. Playtests run in Frankfurt."
  type        = string
  default     = "eu-central-1"
}

variable "db_instance_class" {
  type    = string
  default = "db.r7g.large"
}

variable "max_room_nodes" {
  type    = number
  default = 10
}

variable "cloudflare_account_id" {
  type = string
}

output "cluster_name" {
  value = module.eks.cluster_name
}

output "database_endpoint" {
  value = module.aurora.cluster_endpoint
}

output "valkey_endpoint" {
  value = aws_elasticache_serverless_cache.valkey.endpoint
}
